//! The MPEG and Dolby payloaders (F30 MPG4) on the real path: FFmpeg 8.0.1
//! publishes MPEG-4 Visual, MPEG-2 video, MP2, MP3 and LATM AAC into the
//! binary's own server and reads each back over RTSP (TCP); what it reads is
//! decoded and compared with the clip's own decode, pictures frame by frame,
//! sound byte for byte. MediaMTX 1.21.3 (`#[ignore]`d, `OXRTC_MEDIAMTX`)
//! serves AC-3 and KLV-free MPEG-TS to oxrtc, which hands the AC-3 on to the
//! same reader, and both reference servers pull oxrtc as an RTSP source.
//!
//! Skips itself when a program is missing (and fails where `OXRTC_NO_SKIP` is
//! set).
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use common::*;
use oxrtc::App;
use oxrtc_api::config::parse;
use tokio::process::{Child, Command};

const ANY: &str = "127.0.0.1:0";

/// One codec: how FFmpeg makes the clip, the file of its elementary stream and
/// what `ffprobe` calls it.
struct Clip {
    name: &'static str,
    make: &'static [&'static str],
    /// The muxer of the elementary stream.
    format: &'static str,
    /// What the publisher adds to the RTSP muxer.
    publish: &'static [&'static str],
    probe: &'static str,
}

const VIDEO: &str = "testsrc=size=352x288:rate=25";

const MPEG4: Clip = Clip {
    name: "mpeg4",
    make: &["-f", "lavfi", "-i", VIDEO, "-t", "6", "-c:v", "mpeg4", "-g", "25", "-bf", "2", "-qscale:v", "3"],
    format: "m4v",
    publish: &[],
    probe: "mpeg4",
};
const MPEG2: Clip = Clip {
    name: "mpeg2",
    make: &["-f", "lavfi", "-i", VIDEO, "-t", "6", "-c:v", "mpeg2video", "-g", "12", "-bf", "2", "-b:v", "1M"],
    format: "mpeg2video",
    publish: &[],
    probe: "mpeg2video",
};
const MP2: Clip = Clip {
    name: "mp2",
    make: &["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=44100", "-t", "6", "-c:a", "mp2", "-b:a", "128k"],
    format: "mp2",
    publish: &[],
    probe: "mp2",
};
const MP3: Clip = Clip {
    name: "mp3",
    make: &["-f", "lavfi", "-i", "sine=frequency=660:sample_rate=48000", "-t", "6", "-c:a", "libmp3lame"],
    format: "mp3",
    publish: &[],
    probe: "mp3",
};
const LATM: Clip = Clip {
    name: "latm",
    make: &["-f", "lavfi", "-i", "sine=frequency=550:sample_rate=48000", "-t", "6", "-c:a", "aac"],
    format: "adts",
    publish: &["-rtpflags", "latm"],
    probe: "aac",
};

fn strings(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

/// Runs a program to its end within a minute and returns what it printed.
async fn output(program: &Path, args: &[String], dir: &Path) -> (bool, String) {
    let child = Command::new(program)
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let out = tokio::time::timeout(Duration::from_secs(60), child.wait_with_output()).await;
    let out = out.unwrap_or_else(|_| panic!("{program:?} {args:?} did not end")).unwrap();
    let text = [out.stdout, out.stderr].concat();
    (out.status.success(), String::from_utf8_lossy(&text).into_owned())
}

async fn ffmpeg(tools: &Tools, args: &[&str], dir: &Path) {
    let (ok, said) = output(&tools.ffmpeg, &strings(args), dir).await;
    assert!(ok, "ffmpeg {args:?}: {said}");
}

/// The clip in NUT (its dates kept, to publish) and as its elementary stream
/// (to compare with).
async fn make_clip(tools: &Tools, clip: &Clip, dir: &Path) {
    let mut make = vec!["-v", "error", "-y"];
    make.extend(clip.make);
    make.push("clip.nut");
    ffmpeg(tools, &make, dir).await;
    let es = format!("clip.{}", clip.format);
    // NUT keeps MPEG-4's configuration out of band: the raw stream gets it back.
    let mut copy = vec!["-v", "error", "-y", "-i", "clip.nut", "-c", "copy"];
    if clip.probe == "mpeg4" {
        copy.extend(["-bsf:v", "dump_extra"]);
    }
    copy.extend(["-f", clip.format, &es]);
    ffmpeg(tools, &copy, dir).await;
}

fn background(program: &Path, args: &[String], dir: &Path) -> Child {
    Command::new(program)
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap()
}

/// FFmpeg publishing the clip, over and over, at its own pace.
fn publisher(tools: &Tools, clip: &Clip, url: &str, dir: &Path) -> Child {
    let mut args = strings(&["-v", "error", "-re", "-stream_loop", "-1", "-i", "clip.nut", "-c", "copy"]);
    args.extend(strings(clip.publish));
    args.extend(strings(&["-f", "rtsp", "-rtsp_transport", "tcp", url]));
    background(&tools.ffmpeg, &args, dir)
}

/// What `ffprobe` names the streams of `url`, once it can read them.
async fn probed(tools: &Tools, url: &str, dir: &Path) -> String {
    let args = strings(&[
        "-v",
        "error",
        "-rtsp_transport",
        "tcp",
        "-timeout",
        "20000000",
        "-show_entries",
        "stream=codec_name",
        "-of",
        "csv=p=0",
        url,
    ]);
    let mut said = String::new();
    for _ in 0..40 {
        let (ok, text) = output(&tools.ffprobe, &args, dir).await;
        said = text
            .lines()
            .map(|l| l.trim().trim_end_matches(','))
            .filter(|l| !l.is_empty() && !l.starts_with('['))
            .collect::<Vec<_>>()
            .join(",");
        if ok && !said.is_empty() {
            return said;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    said
}

/// The checksum of every picture FFmpeg decodes from the elementary stream.
async fn pictures(tools: &Tools, file: &str, format: &str, dir: &Path) -> Vec<String> {
    let demuxer = if format == "mpeg2video" { "mpegvideo" } else { format };
    let md5 = format!("{file}.md5");
    ffmpeg(tools, &["-v", "error", "-y", "-f", demuxer, "-i", file, "-f", "framemd5", &md5], dir).await;
    let text = std::fs::read_to_string(dir.join(md5)).unwrap();
    text.lines().filter(|l| !l.starts_with('#')).map(|l| l.rsplit(',').next().unwrap().trim().to_owned()).collect()
}

/// The longest run of consecutive frames of `got` that is a run of `want`.
fn longest_run(got: &[String], want: &[String]) -> usize {
    let mut best = 0;
    let mut row = vec![0usize; want.len() + 1];
    for frame in got {
        for i in (0..want.len()).rev() {
            row[i + 1] = if want[i] == *frame { row[i] + 1 } else { 0 };
            best = best.max(row[i + 1]);
        }
    }
    best
}

/// Reads `url` with FFmpeg for a few seconds into the elementary stream and
/// compares it with the clip.
async fn read_and_compare(tools: &Tools, clip: &Clip, url: &str, dir: &Path) {
    let file = format!("read.{}", clip.format);
    let mut args = vec!["-v", "error", "-y", "-rtsp_transport", "tcp", "-timeout", "20000000", "-i", url];
    // FFmpeg 7.1 marks no AAC packet of RTP as a key one and, copying, writes none
    // before a key one (8.0.1 does): every packet is asked for.
    args.extend(["-t", "4", "-c", "copy", "-copyinkf", "-f", clip.format, &file]);
    ffmpeg(tools, &args, dir).await;
    let es = format!("clip.{}", clip.format);
    if matches!(clip.probe, "mpeg4" | "mpeg2video") {
        let want = pictures(tools, &es, clip.format, dir).await;
        let got = pictures(tools, &file, clip.format, dir).await;
        // The clip loops: a run may cross its end.
        let want = [want.clone(), want].concat();
        let run = longest_run(&got, &want);
        assert!(run >= 50, "{}: {run} consecutive pictures of {} are the clip's own", clip.name, got.len());
        return;
    }
    // Sound: a decoder that joins in the middle does not reproduce the decode of
    // the whole clip, so the frames themselves are compared.
    let want = std::fs::read(dir.join(&es)).unwrap().repeat(3);
    let got = std::fs::read(dir.join(&file)).unwrap();
    assert!(got.len() > 20_000, "{}: {} bytes read", clip.name, got.len());
    // The first frames may be of the join; take the bytes from a little further.
    let probe = &got[4096..4160];
    let at = want.windows(64).position(|w| w == probe);
    let at = at.unwrap_or_else(|| panic!("{}: what was read is nowhere in the clip", clip.name));
    let compared = (got.len() - 4096).min(8192);
    assert_eq!(got[4096..4096 + compared], want[at..at + compared], "{}: the frames read differ", clip.name);
}

fn config(tools: &Tools, streams: &str) -> String {
    format!(
        "api:\n  listen: \"{ANY}\"\n  username: \"admin\"\n  password: \"s3cret-api\"\nrtsp:\n  listen: \"{ANY}\"\n  publish: streams\nwebrtc:\n  listen: \"{ANY}\"\n  \
         candidates: []\nffmpeg:\n  bin: \"{}\"\nstreams:\n{streams}",
        tools.ffmpeg.display(),
    )
}

async fn start(tools: &Tools, streams: &str) -> (App, SocketAddr) {
    let app = App::start(&parse(&config(tools, streams)).unwrap().0, None).await.unwrap();
    let rtsp = app.addresses().rtsp;
    (app, rtsp)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_ffmpeg_publishes_it_reads_back_and_decodes_the_same() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let clips = [MPEG4, MPEG2, MP2, MP3, LATM];
    let streams: String = clips.iter().map(|c| format!("  {}: \"publisher:\"\n", c.name)).collect();
    let (app, rtsp) = start(&tools, &streams).await;
    for clip in &clips {
        let dir: PathBuf = temp_dir(&format!("mpeg-out-{}", clip.name));
        make_clip(&tools, clip, &dir).await;
        let url = format!("rtsp://{rtsp}/{}", clip.name);
        let mut publisher = publisher(&tools, clip, &url, &dir);
        assert_eq!(probed(&tools, &url, &dir).await, clip.probe, "{}", clip.name);
        read_and_compare(&tools, clip, &url, &dir).await;
        let _ = publisher.kill().await;
        remove_dir(&dir).await;
    }
    drop(app);
}

const AC3: Clip = Clip {
    name: "ac3",
    make: &["-f", "lavfi", "-i", "sine=frequency=500:sample_rate=48000", "-t", "6", "-c:a", "ac3", "-ac", "2"],
    format: "ac3",
    publish: &[],
    probe: "ac3",
};

async fn listening(port: u16) {
    for _ in 0..200 {
        if tokio::net::TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("nothing listens on port {port}");
}

/// MediaMTX 1.21.3 takes AC-3 in MPEG-TS over UDP and serves it over RTSP
/// (RFC 4184, syncframes cut at 1448 bytes); oxrtc pulls it from there and
/// FFmpeg reads oxrtc. Then MediaMTX and go2rtc 1.9.15 each pull every MPEG
/// codec from oxrtc as their source: what `ffprobe` reads from them is said,
/// and MediaMTX must read them all.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs MediaMTX: OXRTC_MEDIAMTX"]
async fn ac3_from_mediamtx_and_both_reference_servers_pulling_oxrtc() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let Some(mediamtx) = std::env::var_os("OXRTC_MEDIAMTX").map(PathBuf::from).filter(|p| p.is_file()) else {
        return skip("OXRTC_MEDIAMTX does not name MediaMTX's binary");
    };
    let dir = temp_dir("mpeg-out-peers");
    let (camera, back, go2rtc) = (free_tcp_port(), free_tcp_port(), free_tcp_port());
    let (ts, go2rtc_api) = (free_udp_port(), free_tcp_port());

    let published = [MPEG4, MPEG2, MP2, MP3, LATM];
    let mut streams: String = published.iter().map(|c| format!("  {}: \"publisher:\"\n", c.name)).collect();
    streams.push_str(&format!("  ac3: \"rtsp://127.0.0.1:{camera}/ts#timeout=30\"\n"));
    let (app, rtsp) = start(&tools, &streams).await;

    // The camera side: MediaMTX fed MPEG-TS with AC-3.
    let off = "logLevel: warn\nrtspTransports: [tcp]\nrtmp: no\nhls: no\nwebrtc: no\nsrt: no\nmoq: no\n";
    let config =
        format!("{off}rtspAddress: 127.0.0.1:{camera}\npaths:\n  ts:\n    source: udp+mpegts://127.0.0.1:{ts}\n");
    std::fs::write(dir.join("camera.yml"), config).unwrap();
    let _camera = background(&mediamtx, &strings(&["camera.yml"]), &dir);
    listening(camera).await;

    let ac3_dir = temp_dir("mpeg-out-ac3");
    make_clip(&tools, &AC3, &ac3_dir).await;
    let udp = format!("udp://127.0.0.1:{ts}?pkt_size=1316");
    let feed = ["-v", "error", "-re", "-stream_loop", "-1", "-i", "clip.nut", "-c", "copy", "-f", "mpegts", &udp];
    let _feed = background(&tools.ffmpeg, &strings(&feed), &ac3_dir);
    let ours = format!("rtsp://{rtsp}/ac3");
    assert_eq!(probed(&tools, &ours, &dir).await, "ac3");
    read_and_compare(&tools, &AC3, &ours, &ac3_dir).await;

    // The other side: both reference servers pull oxrtc.
    let mut publishers = Vec::new();
    for clip in &published {
        let dir = temp_dir(&format!("mpeg-out-peer-{}", clip.name));
        make_clip(&tools, clip, &dir).await;
        publishers.push(publisher(&tools, clip, &format!("rtsp://{rtsp}/{}", clip.name), &dir));
    }
    let names: Vec<&str> = published.iter().chain([&AC3]).map(|c| c.name).collect();
    for name in &names {
        let expected = published.iter().chain([&AC3]).find(|c| c.name == *name).unwrap().probe;
        assert_eq!(probed(&tools, &format!("rtsp://{rtsp}/{name}"), &dir).await, expected, "oxrtc's own {name}");
    }
    let paths: String = names
        .iter()
        .map(|n| format!("  {n}:\n    source: rtsp://{rtsp}/{n}\n    rtspTransport: tcp\n    sourceOnDemand: yes\n"))
        .collect();
    std::fs::write(dir.join("back.yml"), format!("{off}rtspAddress: 127.0.0.1:{back}\npaths:\n{paths}")).unwrap();
    let _back = background(&mediamtx, &strings(&["back.yml"]), &dir);
    let relays: String = names.iter().map(|n| format!("  {n}: rtsp://{rtsp}/{n}\n")).collect();
    let config = format!(
        "api:\n  listen: \"127.0.0.1:{go2rtc_api}\"\nrtsp:\n  listen: \"127.0.0.1:{go2rtc}\"\n\
         webrtc:\n  listen: \"\"\nsrtp:\n  listen: \"\"\nstreams:\n{relays}"
    );
    std::fs::write(dir.join("go2rtc.yaml"), config).unwrap();
    let log = std::fs::File::create(dir.join("go2rtc.log")).unwrap();
    let _go2rtc = Command::new(&tools.go2rtc)
        .args(["-config", "go2rtc.yaml"])
        .current_dir(&dir)
        .stdin(Stdio::null())
        .stdout(log)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    listening(back).await;
    listening(go2rtc).await;

    for name in &names {
        let expected = published.iter().chain([&AC3]).find(|c| c.name == *name).unwrap().probe;
        let from_mediamtx = probed(&tools, &format!("rtsp://127.0.0.1:{back}/{name}"), &dir).await;
        // go2rtc is asked once: it announces some of these so that no client can open them.
        let url = format!("rtsp://127.0.0.1:{go2rtc}/{name}");
        let args = [
            "-v",
            "error",
            "-rtsp_transport",
            "tcp",
            "-timeout",
            "10000000",
            "-show_entries",
            "stream=codec_name",
            "-of",
            "csv=p=0",
            &url,
        ];
        let (_, from_go2rtc) = output(&tools.ffprobe, &strings(&args), &dir).await;
        eprintln!("{name}: through MediaMTX {from_mediamtx:?}; through go2rtc {:?}", from_go2rtc.trim());
        assert_eq!(from_mediamtx, expected, "{name} through MediaMTX");
    }
    let log = std::fs::read_to_string(dir.join("go2rtc.log")).unwrap_or_default();
    eprintln!("--- go2rtc\n{log}");
    drop((publishers, app));
}
