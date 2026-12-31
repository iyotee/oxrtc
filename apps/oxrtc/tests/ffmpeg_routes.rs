//! The FFmpeg routes on the real path (F16 FFAPI1, FFAPI2): oxrtc in process
//! with the FFmpeg of this machine, a real tree of media files, the hardware
//! probe running real encodes. The route tests with a stand-in are
//! `crates/api/tests/ffmpeg_routes.rs`; here what the stand-in cannot say:
//! that the facts are the machine's own. Skipped (and passed) without FFmpeg.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use common::*;
use oxrtc::App;
use oxrtc_api::config::parse;

const USER: &str = "admin";
const PASS: &str = "s3cret-api";
const ANY: &str = "127.0.0.1:0";

fn config(tools: &Tools, extra: &str) -> String {
    format!(
        "api:\n  listen: \"{ANY}\"\n  username: \"{USER}\"\n  password: \"{PASS}\"\n\
         rtsp:\n  listen: \"{ANY}\"\nwebrtc:\n  listen: \"{ANY}\"\n  candidates: []\n\
         ffmpeg:\n  bin: \"{}\"\n{extra}",
        tools.ffmpeg.display().to_string().replace('\\', "/"),
    )
}

async fn get(app: &App, path: &str) -> Reply {
    Request::new("GET", path).auth(USER, PASS).send(app.addresses().api).await
}

/// What `ffmpeg -filters` lists, asked of the same FFmpeg.
fn lists_filter(tools: &Tools, name: &str) -> bool {
    let out = std::process::Command::new(&tools.ffmpeg).args(["-hide_banner", "-filters"]).output().unwrap();
    String::from_utf8_lossy(&out.stdout).lines().any(|l| l.split_whitespace().nth(1) == Some(name))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_summary_is_this_machines_ffmpeg_and_the_files_are_the_trees() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg not found") };
    let dir = temp_dir("ffmpeg-routes");
    let media = dir.join("media");
    std::fs::create_dir_all(media.join("sub")).unwrap();
    std::fs::write(media.join("clip.mp4"), vec![0_u8; 12_897_485]).unwrap();
    std::fs::write(media.join("sub").join("song.FLAC"), b"x").unwrap();
    std::fs::write(media.join("notes.txt"), b"x").unwrap();
    let root = media.display().to_string().replace('\\', "/");
    let app = App::start(
        &parse(
            &config(&tools, &format!("  allow_files: [\"{root}\"]\n"))
                .replace("api:\n", "api:\n  allow_stream_changes: true\n"),
        )
        .unwrap()
        .0,
        None,
    )
    .await
    .unwrap();

    let reply = get(&app, "/api/ffmpeg").await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    let summary = reply.json();
    assert!(summary["version"].as_str().is_some_and(|v| !v.is_empty()), "{summary}");
    assert!(summary["libavformat"].as_str().is_some_and(|v| v.contains('.')), "{summary}");
    let encoders = summary["encoders"].as_array().unwrap();
    assert!(!encoders.is_empty(), "{summary}");
    assert_eq!(summary["filters"]["drawtext"], lists_filter(&tools, "drawtext"), "{summary}");
    assert_eq!(summary["filters"]["flite"], lists_filter(&tools, "flite"), "{summary}");
    assert_eq!(summary["allow"], serde_json::json!({"files": 1, "devices": false, "screen": false, "listen": false}));
    assert_eq!(summary["processes"]["max"], 64);
    assert_eq!(summary["hardware"], "off");
    let inputs = summary["inputs"].clone();

    let reply = get(&app, "/api/ffmpeg/files").await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    let sources = reply.json()["sources"].as_array().unwrap().clone();
    let names: Vec<&str> = sources.iter().map(|s| s["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["clip.mp4", "sub/song.FLAC"], "{sources:?}");
    assert!(sources[0]["info"].as_str().unwrap().starts_with("12.3 MiB, 20"), "{sources:?}");
    let url = sources[0]["url"].as_str().unwrap();
    assert!(url.starts_with("ffmpeg:") && url.ends_with("/media/clip.mp4") && !url.contains('\\'), "{url}");
    assert!(std::path::Path::new(url.trim_start_matches("ffmpeg:")).is_file(), "the url names the file: {url}");
    // What the page offers is what a stream may be made of: each `inputs`
    // flag is true exactly when the server takes such a source.
    for (flag, source) in [("files", url), ("virtual", "ffmpeg:virtual?video=testsrc&size=640x360&rate=10#video=h264")]
    {
        let source =
            source.replace('%', "%25").replace('&', "%26").replace('#', "%23").replace('?', "%3F").replace(' ', "%20");
        let path = format!("/api/streams?name=probe_{flag}&src={source}");
        let put = Request::new("PUT", &path);
        let taken = put.auth(USER, PASS).send(app.addresses().api).await;
        assert_eq!(
            inputs[flag].as_bool(),
            Some(taken.status == 200),
            "{flag}: {inputs} {} {}",
            taken.status,
            taken.text()
        );
    }

    let reply = get(&app, "/api/ffmpeg/devices").await;
    assert_eq!(reply.status, 403);
    assert_eq!(reply.text(), "disabled by configuration: set ffmpeg.allow_devices: true in the file");
    drop(app);
    remove_dir(&dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn with_no_root_the_files_are_off_and_with_the_key_the_devices_list_is_empty() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg not found") };
    let app = App::start(&parse(&config(&tools, "  allow_devices: true\n")).unwrap().0, None).await.unwrap();
    let reply = get(&app, "/api/ffmpeg/files").await;
    assert_eq!(reply.status, 403);
    assert_eq!(reply.text(), "disabled by configuration: set ffmpeg.allow_files in the file");
    // No enumerator in this build yet (FFIN6, FFIN7): go2rtc's empty answer.
    let reply = get(&app, "/api/ffmpeg/devices").await;
    assert_eq!((reply.status, reply.text().as_str()), (404, "no sources"));
    let reply = Request::new("GET", "/api/ffmpeg/files").send(app.addresses().api).await;
    assert_eq!(reply.status, 401, "no credential");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_hardware_rows_are_go2rtcs_in_shape_and_kept() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg not found") };
    let app = App::start(&parse(&config(&tools, "")).unwrap().0, None).await.unwrap();
    let first = get(&app, "/api/ffmpeg/hardware").await;
    assert_eq!(first.status, 200, "{}", first.text());
    assert_eq!(first.header("content-type"), Some("application/json"));
    let doc = first.json();
    let rows = doc["sources"].as_array().unwrap();
    assert!(!rows.is_empty(), "{doc}");
    for row in rows {
        assert!(matches!(row["name"].as_str(), Some("OK" | "ERROR")), "{row}");
        let url = row["url"].as_str().unwrap();
        assert!(url.starts_with("ffmpeg:...#video=") && url.contains("#hardware="), "{url}");
    }
    // Kept: the second call is the same answer, with no new probe to wait for.
    let started = std::time::Instant::now();
    let second = get(&app, "/api/ffmpeg/hardware").await;
    assert_eq!(second.json(), doc);
    assert!(started.elapsed() < std::time::Duration::from_secs(2), "{:?}", started.elapsed());
}
