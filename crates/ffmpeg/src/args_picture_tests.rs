//! The H.264 transcode of a camera whose picture size is known (D57): x264's
//! threads sized by the picture reach the command line, and an operator's own
//! count still wins.

use std::collections::BTreeMap;

use super::*;
use crate::h264_transcode_source;

const RELAY: &str = "127.0.0.1:8554";
const OUTPUT: &str = "rtsp://127.0.0.1:8554/_publish/t";

fn args_of(spec: &str, config: &[(&str, &str)]) -> Vec<String> {
    let map: BTreeMap<String, String> = config.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
    plan(&SourceSpec::parse(spec).unwrap(), &Templates::new(&map), RELAY, "camera_1").unwrap().args(OUTPUT)
}

/// Each thread option of the command line with its value.
fn threads(args: &[String]) -> Vec<(String, String)> {
    args.windows(2)
        .filter(|pair| pair[0].starts_with("-threads"))
        .map(|pair| (pair[0].clone(), pair[1].clone()))
        .collect()
}

#[test]
fn a_3840x2160_camera_is_coded_on_four_threads() {
    let spec = h264_transcode_source("camera_1", Some((3840, 2160)));
    assert_eq!(spec, "ffmpeg:camera_1#video=h264#threads=4");
    let args = args_of(&spec, &[]);
    assert_eq!(threads(&args), [("-threads:v".to_owned(), "4".to_owned())], "{args:?}");
    assert!(args.iter().any(|a| a == "libx264"), "{args:?}");
}

#[test]
fn a_full_hd_camera_or_an_unknown_one_keeps_two() {
    for picture in [Some((1920, 1080)), Some((1280, 720)), None] {
        let spec = h264_transcode_source("camera_1", picture);
        assert_eq!(spec, "ffmpeg:camera_1#video=h264");
        assert_eq!(threads(&args_of(&spec, &[])), [("-threads:v".to_owned(), "2".to_owned())], "{picture:?}");
    }
}

#[test]
fn the_operator_s_own_count_comes_after_and_wins() {
    let spec = h264_transcode_source("camera_1", Some((3840, 2160)));
    let args = args_of(&spec, &[("h264", "-c:v libx264 -threads 8")]);
    assert_eq!(threads(&args), [("-threads".to_owned(), "8".to_owned())], "{args:?}");
    let args = args_of(&spec, &[("h264", "-c:v libx264 -x264-params threads=6")]);
    assert!(threads(&args).is_empty(), "{args:?}");
}

#[test]
fn a_thread_count_out_of_range_is_refused() {
    for bad in ["0", "65", "two", "-1", "4.5"] {
        let spec = format!("ffmpeg:camera_1#video=h264#threads={bad}");
        let refused = plan(&SourceSpec::parse(&spec).unwrap(), &Templates::new(&BTreeMap::new()), RELAY, "camera_1");
        assert!(matches!(refused, Err(SpecError::Invalid(ref why)) if why.contains("#threads")), "{bad}: {refused:?}");
    }
    let args = args_of("ffmpeg:camera_1#video=h264#threads=64", &[]);
    assert_eq!(threads(&args), [("-threads:v".to_owned(), "64".to_owned())]);
}

#[test]
fn a_picture_encoded_from_a_stream_by_name_says_whose_it_remakes() {
    // openIVR's live transcode: the camera's late keyframes are read from
    // the stream it encodes (W8).
    let remakes = |spec: &str| {
        let map = BTreeMap::new();
        let plan = plan(&SourceSpec::parse(spec).unwrap(), &Templates::new(&map), RELAY, "camera_1").unwrap();
        plan.remakes().map(str::to_owned)
    };
    assert_eq!(remakes("ffmpeg:camera_1_src#video=h264").as_deref(), Some("camera_1_src"));
    assert_eq!(remakes("ffmpeg:camera_1#video=h265#audio=opus").as_deref(), Some("camera_1"));
    assert_eq!(remakes("ffmpeg:camera_1#audio=opus"), None, "sound alone");
    assert_eq!(remakes("ffmpeg:camera_1#video=copy"), None, "a copy keeps the camera's own keyframes");
    assert_eq!(remakes("ffmpeg:rtsp://192.168.1.9/stream#video=h264"), None, "not a stream of this server");
}
