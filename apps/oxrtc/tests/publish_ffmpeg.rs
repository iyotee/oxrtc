//! A client that publishes into a stream by its name, the real path (F13P2,
//! D182): FFmpeg 8 pushes `-f rtsp` into the binary's own RTSP server with the
//! credential in the URL (a Digest it answers on the first 401), and what it
//! published is read by FFmpeg over RTSP, over `GET /api/stream.mp4`, and by a
//! str0m viewer as a browser's WHEP. A wrong credential is a 401 and a closed
//! connection, a closed policy a 403, and a second FFmpeg takes the name from
//! the first. Skipped (and passed) when FFmpeg or go2rtc is absent.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::net::SocketAddr;
use std::process::Stdio;
use std::time::{Duration, Instant};

use common::*;
use oxrtc::App;
use oxrtc_api::config::parse;
use str0m::format::Codec;
use tokio::process::{Child, Command};

const USER: &str = "admin";
const PASS: &str = "s3cret-api";
const PUBLISH_USER: &str = "camera";
const PUBLISH_PASS: &str = "pub-s3cret";
const ANY: &str = "127.0.0.1:0";

fn config(tools: &Tools, policy: &str) -> String {
    format!(
        "api:\n  listen: \"{ANY}\"\n  username: \"{USER}\"\n  password: \"{PASS}\"\n\
         rtsp:\n  listen: \"{ANY}\"\n  publish: {policy}\n  publish_username: \"{PUBLISH_USER}\"\n  \
         publish_password: \"{PUBLISH_PASS}\"\n\
         webrtc:\n  listen: \"{ANY}\"\n  candidates: []\n\
         ffmpeg:\n  bin: \"{}\"\n\
         streams:\n  cam: \"publisher:\"\n",
        tools.ffmpeg.display(),
    )
}

/// How FFmpeg encodes what it publishes.
#[derive(Clone, Copy)]
enum Media {
    H264Aac,
    H265Opus,
}

/// An FFmpeg that publishes a test picture (a keyframe a second) into `url`, until killed.
fn publisher(tools: &Tools, url: &str, media: Media) -> Child {
    publisher_over(tools, url, media, "tcp")
}

/// [`publisher`] with its media over `transport`.
fn publisher_over(tools: &Tools, url: &str, media: Media, transport: &str) -> Child {
    let mut args: Vec<&str> =
        vec!["-hide_banner", "-loglevel", "error", "-re", "-f", "lavfi", "-i", "testsrc=size=640x360:rate=25"];
    args.extend(["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000"]);
    match media {
        Media::H264Aac => args.extend(["-c:v", "libx264", "-preset", "ultrafast", "-tune", "zerolatency", "-g", "25"]),
        Media::H265Opus => {
            args.extend(["-c:v", "libx265", "-preset", "ultrafast", "-x265-params", "keyint=25:log-level=error"])
        }
    }
    args.extend(["-pix_fmt", "yuv420p"]);
    match media {
        Media::H264Aac => args.extend(["-c:a", "aac", "-b:a", "64k"]),
        Media::H265Opus => args.extend(["-c:a", "libopus", "-ac", "2"]),
    }
    args.extend(["-t", "120", "-rtsp_transport", transport, "-f", "rtsp", url]);
    Command::new(&tools.ffmpeg)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("ffmpeg starts")
}

/// What an FFmpeg that was refused said, once it exited with an error within `within`.
async fn refused(mut child: Child, within: Duration) -> Option<String> {
    use tokio::io::AsyncReadExt;
    let status = tokio::time::timeout(within, child.wait()).await.ok()?.unwrap();
    let mut text = String::new();
    if let Some(mut stderr) = child.stderr.take() {
        let _ = stderr.read_to_string(&mut text).await;
    }
    assert!(!status.success(), "a refused publisher exits with an error: {text}");
    Some(text)
}

async fn listing(api: SocketAddr, src: &str) -> serde_json::Value {
    Request::new("GET", &format!("/api/streams?src={src}")).auth(USER, PASS).send(api).await.json()
}

/// Waits until `check` holds.
async fn until(what: &str, within: Duration, mut check: impl AsyncFnMut() -> bool) {
    let deadline = Instant::now() + within;
    while Instant::now() < deadline {
        if check().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    panic!("{what}: not within {within:?}");
}

/// FFmpeg reads `url` for two seconds and copies it to nowhere.
async fn reads(tools: &Tools, url: &str) -> (bool, String) {
    reads_over(tools, url, "tcp").await
}

async fn reads_over(tools: &Tools, url: &str, transport: &str) -> (bool, String) {
    let output = Command::new(&tools.ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-rtsp_transport", transport])
        .args(["-i", url, "-t", "2", "-c", "copy", "-f", "null", "-"])
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(Duration::from_secs(40), output).await.expect("ffmpeg reads in time").unwrap();
    (output.status.success(), String::from_utf8_lossy(&output.stderr).into_owned())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_ffmpeg_publishes_with_a_digest_is_read_over_rtsp_http_and_webrtc() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let app = App::start(&parse(&config(&tools, "streams")).unwrap().0, None).await.unwrap();
    let addrs = app.addresses();
    let (api, rtsp) = (addrs.api, addrs.rtsp);

    let url = format!("rtsp://{PUBLISH_USER}:{PUBLISH_PASS}@{rtsp}/cam");
    let mut ffmpeg = publisher(&tools, &url, Media::H264Aac);
    until("the stream is published", Duration::from_secs(30), async || {
        listing(api, "cam").await["sources"][0]["state"] == "publishing"
    })
    .await;

    // Read back over RTSP (the readers' side asks nothing here), with both tracks.
    let read_url = format!("rtsp://{rtsp}/cam");
    assert_eq!(codecs(&tools, &read_url).await, "h264,aac");
    let (ok, err) = reads(&tools, &read_url).await;
    assert!(ok, "FFmpeg reads what FFmpeg published: {err}");

    // Over HTTP, as a player is given the URL.
    let http = format!("http://{USER}:{PASS}@{api}/api/stream.mp4?src=cam");
    let output = Command::new(&tools.ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-i", &http, "-t", "2", "-c", "copy", "-f", "null", "-"])
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(Duration::from_secs(40), output).await.unwrap().unwrap();
    assert!(output.status.success(), "stream.mp4: {}", String::from_utf8_lossy(&output.stderr));

    // As a browser's WHEP, picture from the first keyframe.
    let played = whep::play(api, (USER, PASS), "cam", false, 40, Duration::from_secs(30)).await;
    assert_eq!(played.status, 201, "{played:?}");
    assert!(played.connected && played.video_frames >= 40, "the picture plays: {played:?}");
    assert_eq!(played.codecs, vec![Codec::H264], "{played:?}");
    assert_eq!(played.first_keyframe_at, Some(0), "{played:?}");

    // The API says who publishes and never what they proved.
    let listed = listing(api, "cam").await;
    let text = listed.to_string();
    assert!(text.contains("publishing"), "{text}");
    assert!(!text.contains(PUBLISH_PASS), "a credential in the listing: {text}");
    let _ = ffmpeg.kill().await;
    until("the source is idle again", Duration::from_secs(15), async || {
        listing(api, "cam").await["sources"][0]["state"] != "publishing"
    })
    .await;
    drop(app);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wrong_or_missing_credential_is_a_401_and_a_closed_policy_a_403() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let app = App::start(&parse(&config(&tools, "streams")).unwrap().0, None).await.unwrap();
    let rtsp = app.addresses().rtsp;
    for url in [format!("rtsp://{PUBLISH_USER}:wrong@{rtsp}/cam"), format!("rtsp://{rtsp}/cam")] {
        let said = refused(publisher(&tools, &url, Media::H264Aac), Duration::from_secs(20)).await;
        let said = said.expect("a refused publisher exits promptly");
        assert!(said.contains("401"), "{url}: {said}");
    }
    // The reader's credential is not the publisher's: the API's is no way in.
    let url = format!("rtsp://{USER}:{PASS}@{rtsp}/cam");
    let said = refused(publisher(&tools, &url, Media::H264Aac), Duration::from_secs(20)).await.unwrap();
    assert!(said.contains("401"), "{said}");
    // A name no stream has, under `streams`.
    let url = format!("rtsp://{PUBLISH_USER}:{PUBLISH_PASS}@{rtsp}/nothing");
    let said = refused(publisher(&tools, &url, Media::H264Aac), Duration::from_secs(20)).await.unwrap();
    assert!(said.contains("404"), "{said}");
    drop(app);

    let app = App::start(&parse(&config(&tools, "off")).unwrap().0, None).await.unwrap();
    let url = format!("rtsp://{PUBLISH_USER}:{PUBLISH_PASS}@{}/cam", app.addresses().rtsp);
    let said = refused(publisher(&tools, &url, Media::H264Aac), Duration::from_secs(20)).await.unwrap();
    assert!(said.contains("403"), "{said}");
    drop(app);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_publisher_takes_the_name_and_the_viewer_goes_on() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let app = App::start(&parse(&config(&tools, "streams")).unwrap().0, None).await.unwrap();
    let addrs = app.addresses();
    let (api, rtsp) = (addrs.api, addrs.rtsp);
    let url = format!("rtsp://{PUBLISH_USER}:{PUBLISH_PASS}@{rtsp}/cam");
    let mut first = publisher(&tools, &url, Media::H264Aac);
    until("the first publishes", Duration::from_secs(30), async || {
        listing(api, "cam").await["sources"][0]["state"] == "publishing"
    })
    .await;
    let mut second = publisher(&tools, &url, Media::H264Aac);
    let ended = tokio::time::timeout(Duration::from_secs(15), first.wait()).await;
    assert!(ended.is_ok(), "the replaced publisher's connection ends");
    // The stream carries on from the newcomer.
    let played = whep::play(api, (USER, PASS), "cam", false, 40, Duration::from_secs(30)).await;
    assert!(played.connected && played.video_frames >= 40, "{played:?}");
    assert!(second.try_wait().unwrap().is_none(), "the newcomer keeps publishing");
    let _ = second.kill().await;
    drop(app);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn h265_and_opus_are_carried_and_a_viewer_without_h265_gets_h264() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let encoders = Command::new(&tools.ffmpeg).args(["-hide_banner", "-encoders"]).output().await.unwrap();
    let encoders = String::from_utf8_lossy(&encoders.stdout).into_owned();
    if !encoders.contains("libx265") || !encoders.contains("libopus") {
        return skip("this FFmpeg has no libx265 or libopus");
    }
    let app = App::start(&parse(&config(&tools, "streams")).unwrap().0, None).await.unwrap();
    let addrs = app.addresses();
    let (api, rtsp) = (addrs.api, addrs.rtsp);
    let url = format!("rtsp://{PUBLISH_USER}:{PUBLISH_PASS}@{rtsp}/cam");
    let mut ffmpeg = publisher(&tools, &url, Media::H265Opus);
    until("the stream is published", Duration::from_secs(30), async || {
        listing(api, "cam").await["sources"][0]["state"] == "publishing"
    })
    .await;
    assert_eq!(codecs(&tools, &format!("rtsp://{rtsp}/cam")).await, "hevc,opus");
    let played = whep::play(api, (USER, PASS), "cam", false, 40, Duration::from_secs(40)).await;
    assert_eq!(played.status, 201, "{played:?}");
    assert!(played.connected && played.video_frames >= 40, "{played:?}");
    assert_eq!(played.codecs, vec![Codec::H264], "the H.264 of the owner's decision D57: {played:?}");
    let _ = ffmpeg.kill().await;
    drop(app);
}

/// F13S3: the same publication with its media over UDP, read over both
/// transports of RTSP and by a WHEP viewer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn h265_and_opus_published_over_udp_are_read_over_tcp_udp_and_webrtc() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let encoders = Command::new(&tools.ffmpeg).args(["-hide_banner", "-encoders"]).output().await.unwrap();
    let encoders = String::from_utf8_lossy(&encoders.stdout).into_owned();
    if !encoders.contains("libx265") || !encoders.contains("libopus") {
        return skip("this FFmpeg has no libx265 or libopus");
    }
    let text =
        config(&tools, "streams").replace("  publish: streams", "  udp_listen: \"127.0.0.1:0\"\n  publish: streams");
    let app = App::start(&parse(&text).unwrap().0, None).await.unwrap();
    let addrs = app.addresses();
    let (api, rtsp) = (addrs.api, addrs.rtsp);
    let url = format!("rtsp://{PUBLISH_USER}:{PUBLISH_PASS}@{rtsp}/cam");
    // FFmpeg's `udp` fails on a 461 rather than falling back: what plays went over UDP.
    let mut ffmpeg = publisher_over(&tools, &url, Media::H265Opus, "udp");
    until("the stream is published", Duration::from_secs(30), async || {
        listing(api, "cam").await["sources"][0]["state"] == "publishing"
    })
    .await;
    let read_url = format!("rtsp://{rtsp}/cam");
    assert_eq!(codecs(&tools, &read_url).await, "hevc,opus");
    for transport in ["tcp", "udp"] {
        let (ok, err) = reads_over(&tools, &read_url, transport).await;
        assert!(ok, "read over {transport}: {err}");
    }
    let played = whep::play(api, (USER, PASS), "cam", false, 40, Duration::from_secs(40)).await;
    assert!(played.connected && played.video_frames >= 40, "{played:?}");
    assert_eq!(played.codecs, vec![Codec::H264], "{played:?}");
    assert!(ffmpeg.try_wait().unwrap().is_none(), "the publisher is still publishing");
    let _ = ffmpeg.kill().await;
    drop(app);
}
