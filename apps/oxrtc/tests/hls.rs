//! HLS on the running server, the real path (M5 F6): go2rtc and FFmpeg as a
//! camera that sends AAC beside its H.264, oxrtc in process, and FFmpeg's own
//! HLS reader on the URLs a user gives VLC, ffplay or Home Assistant. Both
//! forms (MPEG-TS, and fMP4 with `&mp4`) carry the picture and the sound:
//! ffprobe reads `h264` and `aac` at the camera's rate, `ffmpeg -xerror`
//! decodes both with no error, and a segment alone holds both tracks for its
//! `EXTINF`. The file's `hls:` bounds hold in the running server. Skipped
//! (and passed) when FFmpeg or go2rtc is absent.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::net::SocketAddr;
use std::process::Stdio;

use common::http::Request;
use common::*;
use oxrtc::App;
use oxrtc_api::config::parse;
use serde_json::Value;
use tokio::process::Command;

const USER: &str = "admin";
const PASS: &str = "s3cret-api";
const ANY: &str = "127.0.0.1:0";

fn config(tools: &Tools, camera: &FakeCamera, hls: &str) -> String {
    format!(
        "api:\n  listen: \"{ANY}\"\n  username: \"{USER}\"\n  password: \"{PASS}\"\n\
         rtsp:\n  listen: \"{ANY}\"\nwebrtc:\n  listen: \"{ANY}\"\n  candidates: []\n\
         ffmpeg:\n  bin: \"{}\"\n{hls}\
         streams:\n  aac: \"{}\"\n",
        tools.ffmpeg.display(),
        camera.url("with_sound"),
    )
}

async fn get(api: SocketAddr, target: &str) -> common::http::Reply {
    Request::new("GET", target).auth(USER, PASS).send(api).await
}

/// What ffprobe reads of `url`: each stream's codec, rate and channels, and
/// how many frames of each it counted (with `count`).
async fn streams(tools: &Tools, url: &str, count: bool) -> Vec<Value> {
    let mut command = Command::new(&tools.ffprobe);
    command.args(["-v", "error"]);
    if count {
        command.arg("-count_frames");
    }
    let output = command
        .args(["-show_entries", "stream=codec_name,sample_rate,channels,nb_read_frames,duration:format=duration"])
        .args(["-of", "json", url])
        .stdin(Stdio::null())
        .output()
        .await
        .unwrap();
    assert!(output.status.success(), "ffprobe {url}: {}", String::from_utf8_lossy(&output.stderr));
    let json: Value = serde_json::from_slice(&output.stdout).unwrap();
    let mut streams = json["streams"].as_array().unwrap().clone();
    streams.sort_by_key(|s| s["codec_name"].as_str().unwrap_or_default().to_owned());
    streams
}

fn codecs(streams: &[Value]) -> Vec<&str> {
    streams.iter().map(|s| s["codec_name"].as_str().unwrap()).collect()
}

/// The complete segments a media playlist lists, oldest first: each
/// `EXTINF`, URI and init segment's URI (fMP4).
fn segments(playlist: &str) -> Vec<(f64, String, Option<String>)> {
    let lines: Vec<&str> = playlist.lines().collect();
    let mut map = None;
    let mut out = Vec::new();
    for (at, line) in lines.iter().enumerate() {
        if let Some(uri) = line.strip_prefix("#EXT-X-MAP:URI=\"") {
            map = Some(uri.trim_end_matches('"').to_owned());
        }
        if let Some(extinf) = line.strip_prefix("#EXTINF:") {
            let extinf = extinf.trim_end_matches(',').parse::<f64>().unwrap();
            out.push((extinf, lines[at + 1].to_owned(), map.clone()));
        }
    }
    out
}

/// The sound's packets of a file: presentation time and duration, seconds.
async fn sound_packets(tools: &Tools, path: &str) -> Vec<(f64, f64)> {
    let output = Command::new(&tools.ffprobe)
        .args(["-v", "error", "-select_streams", "a", "-show_entries", "packet=pts_time,duration_time"])
        .args(["-of", "csv=p=0", path])
        .stdin(Stdio::null())
        .output()
        .await
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.lines()
        .filter_map(|l| l.split_once(','))
        .map(|(pts, d)| (pts.parse::<f64>().unwrap(), d.trim_end_matches(',').parse::<f64>().unwrap()))
        .collect()
}

#[tokio::test]
async fn ffmpeg_reads_both_hls_forms_of_a_camera_with_aac_sound() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let camera = FakeCamera::start_with_aac(&tools).await;

    // The file's bounds hold in the running server: two sessions from this
    // address, a third query refused as the limit says, and a query a session
    // already plays answered with it (D81).
    let tight = config(&tools, &camera, "hls:\n  max_sessions_per_ip: 2\n  idle_seconds: 1\n");
    let app = App::start(&parse(&tight).unwrap().0, None).await.unwrap();
    let api = app.addresses().api;
    for query in ["src=aac", "src=aac&mp4"] {
        let master = get(api, &format!("/api/stream.m3u8?{query}")).await;
        assert_eq!(master.status, 200, "{query}: {}", master.text());
        assert!(master.text().contains(",mp4a.40.2\""), "{query}: the sound is in CODECS: {}", master.text());
    }
    let third = get(api, "/api/stream.m3u8?src=aac&n=3").await;
    assert_eq!((third.status, third.text().as_str()), (503, "too many hls sessions"), "hls.max_sessions_per_ip: 2");
    let joined = get(api, "/api/stream.m3u8?src=aac").await;
    assert_eq!(joined.status, 200, "a query already played opens no session: {}", joined.text());
    assert!(app.shutdown().await);

    let app = App::start(&parse(&config(&tools, &camera, "")).unwrap().0, None).await.unwrap();
    let api = app.addresses().api;
    let dir = temp_dir("hls-aac");
    for (form, query, extension) in [("MPEG-TS", "src=aac", "ts"), ("fMP4", "src=aac&mp4", "mp4")] {
        let url = format!("http://{USER}:{PASS}@{api}/api/stream.m3u8?{query}");
        let seen = streams(&tools, &url, false).await;
        assert_eq!(codecs(&seen), ["aac", "h264"], "{form}: {seen:?}");
        assert_eq!((seen[0]["sample_rate"].as_str(), seen[0]["channels"].as_u64()), (Some("16000"), Some(1)), "{form}");

        let output = Command::new(&tools.ffmpeg)
            .args(["-hide_banner", "-v", "error", "-xerror", "-t", "6", "-i", &url, "-map", "0", "-f", "null", "-"])
            .stdin(Stdio::null())
            .output()
            .await
            .unwrap();
        let errors = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        assert!(output.status.success() && errors.is_empty(), "{form}: FFmpeg decodes picture and sound: {errors}");

        // Two segments alone, one after the other: both tracks in each, the
        // pictures its EXTINF says, the sound of one following the other's
        // without a gap or a repeat (the camera's FFmpeg sends five AAC frames
        // a packet, so the sound a segment holds is not cut at its picture's
        // times: only the video's keyframes cut).
        let master = get(api, &format!("/api/stream.m3u8?{query}")).await.text();
        let media = master.lines().last().unwrap().to_owned();
        let mut listed = Vec::new();
        for _ in 0..40 {
            listed = segments(&get(api, &format!("/api/{media}")).await.text());
            if listed.len() >= 2 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
        assert!(listed.len() >= 2, "{form}: two complete segments: {listed:?}");
        let mut sound = Vec::new();
        let mut extinfs = 0.0;
        for (index, (extinf, uri, map)) in listed[listed.len() - 2..].iter().enumerate() {
            let mut bytes = match map {
                Some(init) => get(api, &format!("/api/hls/{init}")).await.body,
                None => Vec::new(),
            };
            let segment = get(api, &format!("/api/hls/{uri}")).await;
            assert_eq!(segment.status, 200, "{form}: {uri}");
            bytes.extend_from_slice(&segment.body);
            let path = dir.join(format!("{index}.{extension}"));
            std::fs::write(&path, &bytes).unwrap();
            let path = path.to_str().unwrap();
            let alone = streams(&tools, path, true).await;
            assert_eq!(codecs(&alone), ["aac", "h264"], "{form}: a segment holds both tracks: {alone:?}");
            let pictures = alone[1]["nb_read_frames"].as_str().unwrap().parse::<f64>().unwrap();
            assert!((pictures - extinf * 25.0).abs() <= 1.0, "{form}: {pictures} pictures for an EXTINF of {extinf}");
            sound.extend(sound_packets(&tools, path).await);
            extinfs += extinf;
        }
        // AAC frames of 1024 samples at 16 kHz: 64 ms each, end to end.
        assert!(sound.iter().all(|(_, d)| (d - 0.064).abs() < 0.001), "{form}: {sound:?}");
        assert!(
            sound.windows(2).all(|w| (w[1].0 - w[0].0 - 0.064).abs() < 0.002),
            "{form}: no gap, no repeat: {sound:?}"
        );
        let held = sound.len() as f64 * 0.064;
        assert!((held - extinfs).abs() <= 0.4, "{form}: {held} s of sound in {extinfs} s of segments");
    }
    remove_dir(&dir).await;
    camera.stop().await;
    assert!(app.shutdown().await);
}

/// FFmpeg's DASH reader on `stream.mpd` of a camera's picture: each segment
/// read once, in order.
/// Its `$Number$` on a timeline is an index into the timeline it holds, so
/// once oxrtc's window had slid it went back for segments it had read at each
/// manifest reload (hundreds of "non monotonically increasing dts" in 10 s,
/// F6's report); `$Time$` it maps across reloads.
#[tokio::test]
async fn ffmpeg_reads_each_dash_segment_once_in_order() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let camera = FakeCamera::start(&tools).await;
    let text = config(&tools, &camera, "").replace(&camera.url("with_sound"), &camera.url("h264"));
    let app = App::start(&parse(&text).unwrap().0, None).await.unwrap();
    let api = app.addresses().api;
    let url = format!("http://{USER}:{PASS}@{api}/api/stream.mpd?src=aac");
    let output = Command::new(&tools.ffmpeg)
        .args(["-hide_banner", "-v", "verbose", "-t", "20", "-i", &url, "-f", "null", "-"])
        .stdin(Stdio::null())
        .output()
        .await
        .unwrap();
    let log = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "{log}");
    let asked: Vec<&str> = log
        .lines()
        .filter_map(|l| l.split("DASH request for url '").nth(1))
        .filter(|u| u.contains("segment.m4s"))
        // Its start (`$Time$`), or its number as it was before F6P.
        .filter_map(|u| u.split("&t=").nth(1).or_else(|| u.split("&n=").nth(1)))
        .filter_map(|t| t.split('\'').next())
        .collect();
    let times: Vec<u64> = asked.iter().map(|t| t.parse().unwrap()).collect();
    // The camera's 2 s groups: ten segments, past the window's seven, so that
    // it slid under the reader.
    assert!(times.len() >= 9, "it read the stream: {asked:?}");
    assert!(times.windows(2).all(|w| w[0] < w[1]), "each segment once, in order: {times:?}");
    let backwards: Vec<&str> =
        log.lines().filter(|l| l.contains("non monotonically") || l.contains("out of order")).collect();
    assert!(backwards.is_empty(), "{} times backwards: {:?}", backwards.len(), backwards.first());
    camera.stop().await;
    assert!(app.shutdown().await);
}
/// FFmpeg's DASH reader on `stream.mpd` of a camera with AAC sound: the
/// picture and the sound as two streams at their own rates, decoded with no
/// error and no time going back. One representation of both read the sound as
/// the picture's stream, on the picture's time base, and never reached `-t`.
#[tokio::test]
async fn ffmpeg_reads_the_picture_and_the_sound_of_dash() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let camera = FakeCamera::start_with_aac(&tools).await;
    let app = App::start(&parse(&config(&tools, &camera, "")).unwrap().0, None).await.unwrap();
    let api = app.addresses().api;
    let seen = streams(&tools, &format!("http://{USER}:{PASS}@{api}/api/stream.mpd?src=aac"), false).await;
    assert_eq!(codecs(&seen), ["aac", "h264"], "{seen:?}");
    assert_eq!((seen[0]["sample_rate"].as_str(), seen[0]["channels"].as_u64()), (Some("16000"), Some(1)));
    // Another query: another DASH session, read from its start.
    let url = format!("http://{USER}:{PASS}@{api}/api/stream.mpd?src=aac&mp4");
    let mut command = Command::new(&tools.ffmpeg);
    command
        .args(["-hide_banner", "-v", "warning", "-xerror", "-t", "8", "-i", &url, "-map", "0", "-f", "null", "-"])
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(std::time::Duration::from_secs(60), command.output())
        .await
        .expect("FFmpeg reached -t 8 within a minute")
        .unwrap();
    let log = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "{log}");
    let backwards: Vec<&str> =
        log.lines().filter(|l| l.contains("non monotonically") || l.contains("out of order")).collect();
    assert!(backwards.is_empty(), "{} times backwards: {:?}", backwards.len(), backwards.first());
    camera.stop().await;
    assert!(app.shutdown().await);
}

/// Each picture's presentation time in a file, seconds.
async fn picture_times(tools: &Tools, path: &str) -> Vec<f64> {
    let output = Command::new(&tools.ffprobe)
        .args(["-v", "error", "-select_streams", "v", "-show_entries", "packet=pts_time", "-of", "csv=p=0", path])
        .stdin(Stdio::null())
        .output()
        .await
        .unwrap();
    String::from_utf8_lossy(&output.stdout).lines().filter_map(|l| l.trim_end_matches(',').parse().ok()).collect()
}

/// A camera whose sound drops out for 2 s while its picture goes on (FFmpeg
/// leaves the sound's frames out, the times kept): every segment read one
/// after the other holds the pictures 40 ms apart, none on the same time.
/// F6P closed any track's gap over a second by shifting every track: the
/// pictures of those 2 s were then all written at one instant, a frozen
/// picture and 50 frames lost a player cannot show (F6P review).
#[tokio::test]
async fn a_camera_whose_sound_drops_out_keeps_its_pictures_in_time() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let camera = FakeCamera::start_with_aac_dropping_out(&tools).await;
    let app = App::start(&parse(&config(&tools, &camera, "")).unwrap().0, None).await.unwrap();
    let api = app.addresses().api;
    let dir = temp_dir("hls-sound-drops-out");
    for (form, query, extension) in [("fMP4", "src=aac&mp4", "mp4"), ("MPEG-TS", "src=aac", "ts")] {
        let master = get(api, &format!("/api/stream.m3u8?{query}")).await.text();
        let media = master.lines().last().unwrap().to_owned();
        // Every segment, once, for 13 s: past one drop-out of the sound.
        let (mut seen, mut bytes) = (Vec::new(), Vec::new());
        let started = std::time::Instant::now();
        while started.elapsed() < std::time::Duration::from_secs(13) {
            for (_, uri, map) in segments(&get(api, &format!("/api/{media}")).await.text()) {
                if seen.contains(&uri) {
                    continue;
                }
                if let (Some(init), true) = (map, bytes.is_empty()) {
                    bytes = get(api, &format!("/api/hls/{init}")).await.body;
                }
                let segment = get(api, &format!("/api/hls/{uri}")).await;
                assert_eq!(segment.status, 200, "{form}: {uri}");
                bytes.extend_from_slice(&segment.body);
                seen.push(uri);
            }
            tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        }
        let path = dir.join(format!("all.{extension}"));
        std::fs::write(&path, &bytes).unwrap();
        let mut times = picture_times(&tools, path.to_str().unwrap()).await;
        // Segment 0 is the first keyframe alone and segment 1 starts at it
        // again (D47, the owner's option (c)): that one picture is read twice -
        // but on MPEG-TS with sound segment 0 waits for a sound frame, and is
        // given up when segment 1 completes first (this camera's sound drops
        // out 2 s in 10).
        let twice = times.len() > 1 && times[0] == times[1];
        assert!(
            twice || form == "MPEG-TS",
            "{form}: the first keyframe twice: {:?} ({} pictures, {} segments, {} bytes, in {:?})",
            times.get(..3),
            times.len(),
            seen.len(),
            bytes.len(),
            started.elapsed()
        );
        if twice {
            times.remove(0);
        }
        assert!(times.len() >= 25 * 8, "{form}: {} pictures in {} segments", times.len(), seen.len());
        let steps: Vec<f64> = times.windows(2).map(|w| w[1] - w[0]).collect();
        let odd: Vec<(usize, f64)> =
            steps.iter().copied().enumerate().filter(|(_, s)| (s - 0.04).abs() > 0.01).collect();
        assert!(odd.is_empty(), "{form}: pictures not 40 ms apart (index, step): {odd:?}");
    }
    remove_dir(&dir).await;
    camera.stop().await;
    assert!(app.shutdown().await);
}

/// Where hls.js starts on a Low-Latency playlist: `PART-HOLD-BACK` behind the
/// newest part, from the first part (the keyframe's, `INDEPENDENT=YES`) of the
/// segment that holds that point - its number, whether it is the one being
/// written (listed after the last `EXTINF`), and that first part's URI.
fn hls_js_start(playlist: &str) -> (u64, bool, String) {
    let hold_back: f64 = playlist
        .split("PART-HOLD-BACK=")
        .nth(1)
        .and_then(|rest| rest.split([',', '\n']).next())
        .unwrap()
        .parse()
        .unwrap();
    // Each segment: its start, its end, its first part's URI, whether open.
    let mut listed: Vec<(f64, f64, Option<String>, bool)> = Vec::new();
    let mut at = 0.0;
    let mut current: Option<(f64, f64, Option<String>)> = None;
    for line in playlist.lines() {
        if let Some(part) = line.strip_prefix("#EXT-X-PART:DURATION=") {
            let duration: f64 = part.split(',').next().unwrap().parse().unwrap();
            let uri = part.split("URI=\"").nth(1).unwrap().split('"').next().unwrap().to_owned();
            let segment = current.get_or_insert((at, at, Some(uri)));
            segment.1 += duration;
        } else if let Some(extinf) = line.strip_prefix("#EXTINF:") {
            let extinf: f64 = extinf.trim_end_matches(',').parse().unwrap();
            let first = current.take().and_then(|c| c.2);
            listed.push((at, at + extinf, first, false));
            at += extinf;
        }
    }
    if let Some((start, end, first)) = current {
        listed.push((start, end, first, true));
    }
    let edge = listed.last().unwrap().1;
    let target = (edge - hold_back).max(0.0);
    let (index, segment) = listed.iter().enumerate().rfind(|(_, s)| s.0 <= target + 1e-6).unwrap();
    let first_msn: u64 =
        playlist.split("#EXT-X-MEDIA-SEQUENCE:").nth(1).unwrap().lines().next().unwrap().parse().unwrap();
    (first_msn + index as u64, segment.3, segment.2.clone().unwrap_or_default())
}

/// The first Low-Latency MPEG-TS playlist of a camera with sound starts
/// hls.js where it finds the sound (the F6P review): hls.js builds its
/// buffers from the first part it reads, and a TS part names no track it
/// holds no frame of. The camera's FFmpeg sends five AAC frames a packet, so
/// the sound of a segment's first 80 ms comes after its part is closed: the
/// keyframe's part holds the picture alone. Answered once the segment being
/// written held `PART-HOLD-BACK` of parts (F6P), the playlist started hls.js
/// at that part, and hls.js 1.7.4 in headless Edge had no sound buffer
/// (`bufferAppendError`) or stalled in two runs of three - now it starts in the
/// complete segment, read whole at once, or at a keyframe's part with sound.
#[tokio::test]
async fn the_first_low_latency_ts_playlist_starts_hls_js_where_the_sound_is() {
    let Some(tools) = Tools::find() else { return skip("FFmpeg or go2rtc not found") };
    let camera = FakeCamera::start_with_aac(&tools).await;
    let app = App::start(&parse(&config(&tools, &camera, "")).unwrap().0, None).await.unwrap();
    let api = app.addresses().api;
    let dir = temp_dir("hls-aac-first");
    for run in 0..3 {
        let master = get(api, "/api/stream.m3u8?src=aac").await.text();
        let media = master.lines().last().unwrap().to_owned();
        let playlist = get(api, &format!("/api/{media}")).await.text();
        let (msn, open, first) = hls_js_start(&playlist);
        if !open {
            continue;
        }
        let part = get(api, &format!("/api/hls/{first}")).await;
        assert_eq!(part.status, 200, "{first}");
        let path = dir.join(format!("{run}.ts"));
        std::fs::write(&path, &part.body).unwrap();
        let sound = sound_packets(&tools, path.to_str().unwrap()).await;
        assert!(
            !sound.is_empty(),
            "run {run}: hls.js starts at segment {msn}'s first part, which holds no sound: {playlist}"
        );
    }
    remove_dir(&dir).await;
    camera.stop().await;
    assert!(app.shutdown().await);
}
