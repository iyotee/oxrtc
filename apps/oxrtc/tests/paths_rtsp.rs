//! What an RTSP client may call a stream (N-PATHS-REGEX PE2, D(A)), on the real
//! path: FFmpeg's ffprobe reads `rtsp://<oxrtc>/<name>` over TCP, against a
//! camera that is go2rtc 1.9.15 with its own test picture.
//!
//! The names are the ones go2rtc and MediaMTX both accept in a URL: a name
//! with slashes (`live/cam1`, `a/b`), a space written `%20`, a colon, an
//! accented letter, the longest name (256 bytes), a name that itself ends in
//! what looks like the control of a SETUP URL (`cam/trackID=0`) and a request
//! that names a stream through that control (`live/cam1/trackID=0`). What is
//! no name is refused with the status MediaMTX and go2rtc give: `404` for a
//! name no stream has, `400` for a path that does not decode. Skipped (and
//! passed) when FFmpeg or go2rtc is absent.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::process::Stdio;
use std::time::Duration;

use common::*;
use oxrtc::App;
use oxrtc_api::config::parse;
use tokio::process::Command;

const ANY: &str = "127.0.0.1:0";

/// The longest name a configuration may give a stream.
fn longest() -> String {
    let mut name = String::from("long/");
    while name.len() < 256 {
        name.push('n');
    }
    name
}

fn config(camera: &FakeCamera) -> String {
    let source = camera.url("h264");
    let mut text = format!(
        "api:\n  listen: \"{ANY}\"\n  username: \"admin\"\n  password: \"s3cret-api\"\nrtsp:\n  listen: \"{ANY}\"\nwebrtc:\n  listen: \"{ANY}\"\n  candidates: []\nstreams:\n"
    );
    for name in ["live/cam1", "a/b", "a b", "x:y", "caf\u{e9}", "cam/trackID=0", "dir/deep/er/cam"] {
        text.push_str(&format!("  \"{name}\": \"{source}\"\n"));
    }
    text.push_str(&format!("  \"{}\": \"{source}\"\n", longest()));
    text
}

/// What ffprobe says reading `url`: its status and the last words it printed.
async fn read(tools: &Tools, url: &str) -> (bool, String) {
    let output = Command::new(&tools.ffprobe)
        .args(["-v", "error", "-rtsp_transport", "tcp", "-select_streams", "v:0"])
        .args(["-show_entries", "stream=codec_name", "-of", "csv=p=0", "-i", url])
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(Duration::from_secs(40), output).await.expect("ffprobe in time").unwrap();
    let text = if output.status.success() { &output.stdout } else { &output.stderr };
    (output.status.success(), String::from_utf8_lossy(text).trim().to_owned())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_client_reads_a_stream_by_any_name_a_url_can_carry() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let camera = FakeCamera::start(&tools).await;
    let app = App::start(&parse(&config(&camera)).unwrap().0, None).await.unwrap();
    let rtsp = app.addresses().rtsp;
    let long = longest();
    let reads = [
        "live/cam1",
        "/live/cam1",
        "a/b",
        "a%20b",
        "x:y",
        "x%3Ay",
        "caf%C3%A9",
        "dir/deep/er/cam",
        "cam/trackID=0",
        // A SETUP-shaped URL of a stream that has no such name: the stream without its control.
        "live/cam1/trackID=0",
        "live/cam1/streamid=1",
        long.as_str(),
    ];
    for name in reads {
        let (ok, said) = read(&tools, &format!("rtsp://{rtsp}/{name}")).await;
        assert!(ok && said == "h264", "{name}: {ok} {said}");
    }
    drop(app);
    camera.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_name_that_is_no_stream_is_a_404_and_a_path_that_does_not_decode_a_400() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let camera = FakeCamera::start(&tools).await;
    let app = App::start(&parse(&config(&camera)).unwrap().0, None).await.unwrap();
    let rtsp = app.addresses().rtsp;
    let too_long = format!("{}n", longest());
    for (name, status) in [
        ("nothing", "404"),
        ("live", "404"),
        ("live/cam", "404"),
        ("live%2Fcam1x", "404"),
        ("a%2F..%2Fb", "404"),
        ("cam/trackID=1", "404"),
        ("a%zz", "400"),
        ("a%", "400"),
        ("a%ff", "400"),
        (too_long.as_str(), "404"),
    ] {
        let (ok, said) = read(&tools, &format!("rtsp://{rtsp}/{name}")).await;
        assert!(!ok && said.contains(status), "{name}: {ok} {said}");
    }
    drop(app);
    camera.stop().await;
}
