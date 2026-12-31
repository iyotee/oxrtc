//! HLS as a source, through FFmpeg (HSPR2): what `ffmpeg:http://.../index.m3u8`
//! does today on the real path. FFmpeg packages a live window (MPEG-TS, fMP4,
//! AES-128, a master playlist, a playlist that ends), a small origin serves it,
//! oxrtc reads it with the real FFmpeg and a WebRTC viewer decodes what comes
//! out; a playlist that names what it should not (`tcp:`, `udp:`, `file:`,
//! `data:`) reaches nothing, against a bare FFmpeg that does. Skipped (and
//! passed) when FFmpeg or go2rtc is absent.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use common::hls_origin::{HlsOrigin, Packaging};
use common::launch::{API_PASS, API_USER, Ports, wait_healthy};
use common::*;
use tokio::process::Command;

/// A configuration with `streams` (YAML lines under `streams:`); the extra lines
/// (`ffmpeg:` templates) go under `ffmpeg:`.
fn config(dir: &std::path::Path, tools: &Tools, ports: &Ports, streams: &str, templates: &str) -> PathBuf {
    let text = format!(
        "api:\n  listen: \"127.0.0.1:{api}\"\n  username: \"{API_USER}\"\n  password: \"{API_PASS}\"\n\
         rtsp:\n  listen: \"127.0.0.1:{rtsp}\"\n\
         webrtc:\n  listen: \"127.0.0.1:{webrtc}\"\n  candidates: []\n\
         ffmpeg:\n  bin: \"{ffmpeg}\"\n{templates}\
         log:\n  level: info\n\
         streams:\n{streams}",
        api = ports.api,
        rtsp = ports.rtsp,
        webrtc = ports.webrtc,
        ffmpeg = tools.ffmpeg.display(),
    );
    let path = dir.join("oxrtc.yaml");
    std::fs::write(&path, text).unwrap();
    path
}

/// Reads `source` as the stream `cam` with a WebRTC viewer for `frames` pictures;
/// the picture's keyframe position and the stream's codecs as RTSP gives them.
async fn viewed(tools: &Tools, tag: &str, source: &str, templates: &str, frames: usize) -> (whep::Played, String) {
    let dir = temp_dir(tag);
    let ports = Ports::free();
    let oxrtc = Oxrtc::start(&config(&dir, tools, &ports, &format!("  cam: [\"{source}\"]\n"), templates));
    wait_healthy(ports.api()).await;
    let played =
        whep::play_as(ports.api(), (API_USER, API_PASS), "cam", None, false, frames, Duration::from_secs(40)).await;
    let url = format!("rtsp://{API_USER}:{API_PASS}@127.0.0.1:{}/cam", ports.rtsp);
    let codecs = codecs(tools, &url).await;
    drop(oxrtc);
    remove_dir(&dir).await;
    (played, codecs)
}

async fn origin(tools: &Tools, tag: &str, how: Packaging, seconds: u32) -> (HlsOrigin, PathBuf) {
    let dir = temp_dir(tag);
    let mut origin = HlsOrigin::serve(&dir).await;
    origin.package(tools, how, seconds).await;
    (origin, dir)
}

fn assert_played(played: &whep::Played, codecs: &str) {
    assert_eq!(played.status, 201, "{played:?}");
    assert!(played.connected && played.video_frames >= 25, "{played:?}");
    assert_eq!(played.first_keyframe_at, Some(0), "the first picture is a keyframe: {played:?}");
    assert!(codecs.contains("h264"), "the stream's codecs: {codecs:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_mpeg_ts_playlist_is_read_with_the_picture_copied_and_the_sound_transcoded() {
    let Some(tools) = Tools::find() else { return };
    let (origin, dir) = origin(&tools, "hls-ts", Packaging::Ts, 120).await;
    let source = format!("ffmpeg:{}#video=copy#audio=aac", origin.url("index.m3u8"));
    let (played, codecs) = viewed(&tools, "hls-ts-run", &source, "", 25).await;
    assert_played(&played, &codecs);
    assert!(codecs.contains("aac"), "the sound is in the stream: {codecs:?}");
    assert!(origin.seen.count(".ts") >= 3 && origin.seen.count("index.m3u8") >= 2, "{:?}", origin.seen.paths);
    drop(origin);
    remove_dir(&dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_fmp4_playlist_which_go2rtc_reader_refuses_is_read_through_ffmpeg() {
    let Some(tools) = Tools::find() else { return };
    let (origin, dir) = origin(&tools, "hls-fmp4", Packaging::Fmp4, 120).await;
    let source = format!("ffmpeg:{}#video=copy#audio=aac", origin.url("index.m3u8"));
    let (played, codecs) = viewed(&tools, "hls-fmp4-run", &source, "", 25).await;
    assert_played(&played, &codecs);
    assert!(origin.seen.count(".m4s") >= 3 && origin.seen.count("init.mp4") >= 1, "{:?}", origin.seen.paths);
    drop(origin);
    remove_dir(&dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_picture_transcoded_to_h264_from_a_playlist_reaches_a_viewer() {
    let Some(tools) = Tools::find() else { return };
    let (origin, dir) = origin(&tools, "hls-h264", Packaging::Ts, 120).await;
    let source = format!("ffmpeg:{}#video=h264", origin.url("index.m3u8"));
    let (played, codecs) = viewed(&tools, "hls-h264-run", &source, "", 25).await;
    // The keyframe a viewer starts on is `cold_transcode.rs`'s subject, for a transcode of any source: here the
    // 25 pictures are H.264 that was encoded from the playlist's, whatever the load of the machine.
    assert_eq!(played.status, 201, "{played:?}");
    assert!(played.connected && played.video_frames >= 25, "{played:?}");
    assert!(codecs.contains("h264"), "the stream's codecs: {codecs:?}");
    drop(origin);
    remove_dir(&dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_master_playlist_is_followed_to_its_variant() {
    let Some(tools) = Tools::find() else { return };
    let (origin, dir) = origin(&tools, "hls-master", Packaging::Ts, 120).await;
    origin.replace(
        "master.m3u8",
        "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-STREAM-INF:BANDWIDTH=900000,RESOLUTION=640x360,CODECS=\"avc1.42c01e,mp4a.40.2\"\nindex.m3u8\n",
    );
    let source = format!("ffmpeg:{}#video=copy#audio=aac", origin.url("master.m3u8"));
    let (played, codecs) = viewed(&tools, "hls-master-run", &source, "", 25).await;
    assert_played(&played, &codecs);
    assert!(origin.seen.count("master.m3u8") >= 1 && origin.seen.count("index.m3u8") >= 2, "{:?}", origin.seen.paths);
    drop(origin);
    remove_dir(&dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_aes_128_playlist_is_decrypted_by_ffmpeg() {
    let Some(tools) = Tools::find() else { return };
    let (origin, dir) = origin(&tools, "hls-aes", Packaging::TsAes128, 120).await;
    let playlist = std::fs::read_to_string(dir.join("index.m3u8")).unwrap();
    assert!(playlist.contains("#EXT-X-KEY:METHOD=AES-128"), "the packager encrypted: {playlist}");
    let source = format!("ffmpeg:{}#video=copy#audio=aac", origin.url("index.m3u8"));
    let (played, codecs) = viewed(&tools, "hls-aes-run", &source, "", 25).await;
    assert_played(&played, &codecs);
    assert!(origin.seen.count("key.bin") >= 1, "the key was fetched: {:?}", origin.seen.paths);
    drop(origin);
    remove_dir(&dir).await;
}

/// A playlist that has ended (`#EXT-X-ENDLIST`) is a recording, and a live one
/// hands over a whole segment at once: the `hls` template reads both at the
/// media's own pace (`-re`), so a viewer is shown a picture every 40 ms. Read
/// as fast as the network gives it, the recording was gone before the viewer
/// had connected, and a browser watching a live playlist dropped most pictures
/// (bench HS01: 9 of 25 a second).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_playlist_is_played_at_its_own_pace() {
    let Some(tools) = Tools::find() else { return };
    let (origin, dir) = origin(&tools, "hls-end", Packaging::Ts, 8).await;
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while !std::fs::read_to_string(dir.join("index.m3u8")).unwrap_or_default().contains("#EXT-X-ENDLIST") {
        assert!(std::time::Instant::now() < deadline, "the packager did not end");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let source = format!("ffmpeg:{}#video=copy", origin.url("index.m3u8"));
    let started = std::time::Instant::now();
    let (played, codecs) = viewed(&tools, "hls-end-run", &source, "", 100).await;
    assert_played(&played, &codecs);
    assert!(played.video_frames >= 100, "{played:?}");
    // 100 pictures are 4 s of the recording, of which the viewer's join replays
    // one second at most (the GOP cache).
    assert!(started.elapsed() >= Duration::from_millis(3500), "{:?}: {played:?}", started.elapsed());
    drop(origin);
    remove_dir(&dir).await;
}

/// A playlist of one segment, named `name`.
fn playlist_of(name: &str) -> String {
    format!("#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:2\n#EXT-X-MEDIA-SEQUENCE:0\n#EXTINF:2.0,\n{name}\n")
}

/// What a hostile origin names in its playlist: a socket on this machine, a
/// datagram, a file, a `data:` URI (real pictures), a `concat:` of files, a window of a file,
/// each with no extension (FFmpeg's own filter on them is off for a playlist,
/// see the `hls` template) and with `.ts`.
fn hostile_names(canary_tcp: u16, canary_udp: u16, secret: &str, data: &str) -> Vec<String> {
    let mut names = vec![
        format!("tcp://127.0.0.1:{canary_tcp}/a.ts"),
        format!("tcp://127.0.0.1:{canary_tcp}/stream"),
        format!("udp://127.0.0.1:{canary_udp}/b.ts"),
        format!("rtp://127.0.0.1:{canary_udp}/c.ts"),
        format!("file:///{secret}"),
        format!("concat:{secret}|{secret}"),
        format!("subfile,,start,0,end,0,,:{secret}"),
        data.to_owned(),
    ];
    names.push(format!("crypto:file:///{secret}"));
    names
}

struct Canary {
    tcp: tokio::net::TcpListener,
    udp: tokio::net::UdpSocket,
}

impl Canary {
    async fn new() -> Self {
        Self {
            tcp: tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(),
            udp: tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap(),
        }
    }

    fn ports(&self) -> (u16, u16) {
        (self.tcp.local_addr().unwrap().port(), self.udp.local_addr().unwrap().port())
    }

    /// Whether something connected or sent in `within`.
    async fn touched(&self, within: Duration) -> bool {
        let mut datagram = [0u8; 64];
        tokio::select! {
            r = self.tcp.accept() => r.is_ok(),
            r = self.udp.recv_from(&mut datagram) => r.is_ok(),
            () = tokio::time::sleep(within) => false,
        }
    }
}

/// `seconds` of MPEG-TS (H.264, 160x90 at 10 pictures a second) in `file`.
async fn tiny_ts(tools: &Tools, file: &std::path::Path, seconds: &str) {
    let made = Command::new(&tools.ffmpeg)
        .args(["-hide_banner", "-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=160x90:rate=10", "-t", seconds])
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-g", "10", "-pix_fmt", "yuv420p", "-f", "mpegts"])
        .arg(file)
        .stdin(Stdio::null())
        .status()
        .await
        .unwrap();
    assert!(made.success());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_playlist_that_names_a_socket_or_a_file_reaches_nothing() {
    use base64::Engine as _;
    let Some(tools) = Tools::find() else { return };
    let dir = temp_dir("hls-hostile");
    let secret = dir.join("secret.ts");
    std::fs::write(&secret, b"not a stream").unwrap();
    let secret = secret.display().to_string().replace('\\', "/");
    tiny_ts(&tools, &dir.join("tiny.ts"), "8").await;
    tiny_ts(&tools, &dir.join("short.ts"), "2").await;
    let data = format!(
        "data:video/mp2t;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(std::fs::read(dir.join("short.ts")).unwrap())
    );
    let origin = HlsOrigin::serve(&dir).await;
    // The control: the same shape of playlist with a lawful segment, played in full: the silence below is the
    // hostile names' and not a harness that cannot show a picture. (FFmpeg 8.0.1's own HLS demuxer refuses
    // every one of them by itself, bare: measured, `data:` included; the whitelist is what holds for the
    // FFmpeg builds that do not, which `ffmpeg.bin` may name.)
    origin.replace("ok.m3u8", &format!("{}#EXT-X-ENDLIST\n", playlist_of(&origin.url("tiny.ts"))));

    // oxrtc: one stream per hostile name (a playlist of one segment), each read by a viewer for a while.
    let canary = Canary::new().await;
    let (tcp, udp) = canary.ports();
    for (n, name) in hostile_names(tcp, udp, &secret, &data).iter().enumerate() {
        origin.replace(&format!("h{n}.m3u8"), &playlist_of(name));
    }
    let streams: Vec<String> = (0..hostile_names(tcp, udp, &secret, &data).len())
        .map(|n| format!("  h{n}: [\"ffmpeg:{}#video=copy\"]\n", origin.url(&format!("h{n}.m3u8"))))
        .collect();
    let ports = Ports::free();
    let ok = format!("  ok: [\"ffmpeg:{}#video=copy#input=paced\"]\n", origin.url("ok.m3u8"));
    let path = config(&dir, &tools, &ports, &(streams.concat() + &ok), "  paced: -re -i {input}\n");
    let oxrtc = Oxrtc::start(&path);
    wait_healthy(ports.api()).await;
    let lawful = whep::play_as(ports.api(), (API_USER, API_PASS), "ok", None, false, 5, Duration::from_secs(30)).await;
    assert!(lawful.video_frames >= 5, "the control plays: {lawful:?}");
    for n in 0..streams.len() {
        let played =
            whep::play_as(ports.api(), (API_USER, API_PASS), &format!("h{n}"), None, false, 5, Duration::from_secs(3))
                .await;
        assert_eq!(played.video_frames, 0, "a hostile playlist is no picture (h{n}): {played:?}");
        assert!(
            origin.seen.count(&format!("h{n}.m3u8")) >= 1,
            "h{n}: FFmpeg read the playlist: {:?}",
            origin.seen.paths
        );
    }
    assert!(!canary.touched(Duration::from_secs(1)).await, "oxrtc's FFmpeg reached what a playlist named");
    drop(oxrtc);
    drop(origin);
    remove_dir(&dir).await;
}
