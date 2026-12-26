//! The access policy on the real FFmpeg (F16 FFIN3): a file under a root plays
//! through the arguments the policy builds, and what a playlist, a list or a
//! redirect names outside it is refused by FFmpeg itself, whatever the plan
//! let through. Each refusal here was measured first on FFmpeg 8.0.1 (the
//! `file,crypto` whitelist alone let a local playlist read `../secret.ts`).
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

mod common;
mod play_support;

use std::path::{Path, PathBuf};
use std::process::Command;

use common::ffmpeg;
use oxrtc_ffmpeg::{AccessPolicy, FILE_DEMUXERS, HTTP_PROTOCOLS, PathError, file_input_args};
use play_support::{Body, route, stand};

/// FFmpeg with `args`: whether it ended well, and what it said.
fn run(bin: &Path, args: &[String]) -> (bool, String) {
    let output = Command::new(bin)
        .args(["-hide_banner", "-nostdin", "-v", "error"])
        .args(args)
        .args(["-t", "1", "-f", "null", "-"])
        .output()
        .unwrap();
    (output.status.success(), String::from_utf8_lossy(&output.stderr).into_owned())
}

/// A clip of one second, made by `args` after the test source.
fn make(bin: &Path, dir: &Path, name: &str, source: &str, args: &[&str]) -> PathBuf {
    let path = dir.join(name);
    let status = Command::new(bin)
        .args(["-hide_banner", "-v", "error", "-y", "-f", "lavfi", "-i", source, "-t", "1"])
        .args(args)
        .arg(&path)
        .status()
        .unwrap();
    assert!(status.success(), "{name}: the clip was not made");
    path
}

const VIDEO: &str = "testsrc=size=160x120:rate=10";
const SOUND: &str = "sine=frequency=440:duration=1";

fn policy(root: &Path) -> AccessPolicy {
    AccessPolicy { files: vec![root.to_owned()], ..AccessPolicy::default() }
}

/// Every container the demuxer list names for a file plays through the
/// arguments the policy builds: the list is not so narrow that it breaks the
/// formats a camera's recordings and an operator's clips are in.
#[test]
fn a_file_of_each_common_container_plays_under_the_whitelists() {
    let Some(bin) = ffmpeg() else { return };
    let dir = tempfile::tempdir().unwrap();
    let clips = [
        make(&bin, dir.path(), "a.mp4", VIDEO, &["-c:v", "mpeg4"]),
        make(&bin, dir.path(), "a.mkv", VIDEO, &["-c:v", "mpeg4"]),
        make(&bin, dir.path(), "a.ts", VIDEO, &["-c:v", "mpeg4"]),
        make(&bin, dir.path(), "a.avi", VIDEO, &["-c:v", "mpeg4"]),
        make(&bin, dir.path(), "a.flv", VIDEO, &["-c:v", "flv1"]),
        make(&bin, dir.path(), "a.wav", SOUND, &["-c:a", "pcm_s16le"]),
        make(&bin, dir.path(), "a.flac", SOUND, &["-c:a", "flac"]),
        make(&bin, dir.path(), "a.aac", SOUND, &["-c:a", "aac"]),
    ];
    let access = policy(dir.path());
    for clip in clips {
        let name = clip.file_name().unwrap().to_string_lossy().into_owned();
        let file = access.file(&name).unwrap();
        let (ok, said) = run(&bin, &file_input_args(&file));
        assert!(ok, "{name}: {said}");
    }
}

/// Names a file system allows that look like options, patterns or percent
/// escapes: each is one `file:` argument and plays.
#[test]
fn names_that_look_like_options_or_patterns_play_as_the_file_they_are() {
    let Some(bin) = ffmpeg() else { return };
    let dir = tempfile::tempdir().unwrap();
    let base = make(&bin, dir.path(), "base.mp4", VIDEO, &["-c:v", "mpeg4"]);
    let access = policy(dir.path());
    for name in
        ["-i.mp4", "a b.mp4", "100%.mp4", "x#y.mp4", "a,b.mp4", "lavfi.mp4", "a=b.mp4", "caf\u{e9}.mp4", "%03d.mp4"]
    {
        std::fs::copy(&base, dir.path().join(name)).unwrap();
        // A name that starts with `-` is refused as written and read in full.
        let text = if name.starts_with('-') { dir.path().join(name).display().to_string() } else { name.to_owned() };
        let file = access.file(&text).unwrap_or_else(|e| panic!("{name}: {e}"));
        let (ok, said) = run(&bin, &file_input_args(&file));
        assert!(ok, "{name}: {said}");
    }
    assert_eq!(access.file("-i.mp4").unwrap_err(), PathError::Option);
}

/// A local playlist or list names other files, and the protocol whitelist
/// lets `file` through for the playlist itself: the demuxer list is what
/// refuses it, before any segment is opened.
#[test]
fn a_local_playlist_or_list_is_refused_whatever_it_names() {
    let Some(bin) = ffmpeg() else { return };
    let outer = tempfile::tempdir().unwrap();
    let secret = make(&bin, outer.path(), "secret.ts", VIDEO, &["-c:v", "mpeg4"]);
    let root = outer.path().join("root");
    std::fs::create_dir(&root).unwrap();
    let absolute = secret.display().to_string().replace('\\', "/");
    let hls = |segment: &str| {
        format!("#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:3\n#EXTINF:1,\n{segment}\n#EXT-X-ENDLIST\n")
    };
    let lists = [
        ("relative.m3u8", hls("../secret.ts")),
        ("absolute.m3u8", hls(&absolute)),
        ("url.m3u8", hls(&format!("file:///{}", absolute.trim_start_matches('/')))),
        ("relative.ffconcat", "ffconcat version 1.0\nfile '../secret.ts'\n".to_owned()),
        ("absolute.ffconcat", format!("ffconcat version 1.0\nfile '{absolute}'\n")),
        ("clip.m3u8", hls("seg.ts")),
    ];
    // A segment of the root's own, so that a playlist that stays in it would play without the list.
    make(&bin, &root, "seg.ts", VIDEO, &["-c:v", "mpeg4"]);
    let access = policy(&root);
    for (name, text) in lists {
        std::fs::write(root.join(name), text).unwrap();
        // The path check accepts it: it is a regular file under the root.
        let file = access.file(name).unwrap();
        let (ok, said) = run(&bin, &file_input_args(&file));
        assert!(!ok, "{name} was read: {said}");
        assert!(
            said.contains("whitelist") || said.contains("Invalid") || said.contains("not permitted"),
            "{name}: {said}"
        );
    }
    // The demuxer list is what said no: the same list with HLS added reads the outside file.
    let widened = format!("{FILE_DEMUXERS},hls");
    let args: Vec<String> = ["-protocol_whitelist", "file,crypto", "-format_whitelist", widened.as_str(), "-i"]
        .map(String::from)
        .into_iter()
        .chain([format!("file:{}", root.join("relative.m3u8").display())])
        .collect();
    let (ok, said) = run(&bin, &args);
    assert!(ok, "the widened list does not read the outside segment, so the test proves nothing: {said}");
}

/// An HLS playlist over HTTP plays its segments, and cannot name a local
/// file, a pipe or a datagram socket.
#[tokio::test(flavor = "multi_thread")]
async fn a_playlist_over_http_plays_its_segments_and_names_nothing_but_http() {
    let Some(bin) = ffmpeg() else { return };
    let dir = tempfile::tempdir().unwrap();
    let segment = std::fs::read(make(&bin, dir.path(), "seg.ts", VIDEO, &["-c:v", "mpeg4"])).unwrap();
    let secret = dir.path().join("seg.ts").display().to_string().replace('\\', "/");
    let list = |uri: &str| {
        format!("#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:3\n#EXTINF:1,\n{uri}\n#EXT-X-ENDLIST\n").into_bytes()
    };
    let mime = "application/vnd.apple.mpegurl";
    let server = stand(vec![
        ("/seg.ts", route("video/mp2t", Body::Static(segment))),
        ("/good.m3u8", route(mime, Body::Static(list("seg.ts")))),
        ("/file.m3u8", route(mime, Body::Static(list(&format!("file:///{}", secret.trim_start_matches('/')))))),
        ("/udp.m3u8", route(mime, Body::Static(list("udp://127.0.0.1:9/x.ts")))),
        ("/pipe.m3u8", route(mime, Body::Static(list("pipe:0")))),
        ("/concat.m3u8", route(mime, Body::Static(list("concat:seg.ts|seg.ts")))),
    ])
    .await;
    let args = |name: &str| ["-protocol_whitelist", HTTP_PROTOCOLS, "-i", &server.url(name)].map(String::from).to_vec();
    let (ok, said) = run(&bin, &args("/good.m3u8"));
    assert!(ok, "a playlist of its own segments: {said}");
    for name in ["/file.m3u8", "/udp.m3u8", "/pipe.m3u8", "/concat.m3u8"] {
        let (ok, said) = run(&bin, &args(name));
        assert!(!ok, "{name} was played: {said}");
    }
}
