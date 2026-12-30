//! TLS controls of the HLS client (N-HLS-SRC HSEN2) on the real path:
//! MediaMTX 1.21.3 serving HLS with a self-signed certificate
//! (`hlsEncryption: yes`), an FFmpeg publisher behind it. The certificate is
//! refused by default, accepted when it is pinned (`#fingerprint`, MediaMTX's
//! own `sourceFingerprint`), and unchecked with `#insecure` or go2rtc's
//! `httpx://`. Needs `OXRTC_MEDIAMTX` (or this machine's own copy) and FFmpeg;
//! where `OXRTC_NO_SKIP` is set, as in CI, their absence fails the test.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use base64::Engine as _;
use oxrtc_core::{SourceError, SourceSpec};
use oxrtc_http_client::{Client, ClientOptions, HttpClientConfig, HttpFactory, Kind, Request};
use sha2::{Digest as _, Sha256};
use url::Url;

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn skip(why: &str) {
    assert!(std::env::var_os("OXRTC_NO_SKIP").is_none(), "{why}: a skip is a failure where OXRTC_NO_SKIP is set");
    eprintln!("SKIP: {why}");
}

fn mediamtx() -> Option<PathBuf> {
    let path = std::env::var("OXRTC_MEDIAMTX")
        .unwrap_or_else(|_| "K:/LABS/CascadeProjects/bench-bin/mediamtx-v1.21.3/mediamtx.exe".to_owned());
    let path = PathBuf::from(path);
    path.is_file().then_some(path)
}

fn ffmpeg() -> Option<PathBuf> {
    let path = std::env::var_os("OXRTC_FFMPEG").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("ffmpeg"));
    let found = Command::new(&path).arg("-version").stdout(Stdio::null()).stderr(Stdio::null()).status();
    found.is_ok_and(|status| status.success()).then_some(path)
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn pem(label: &str, der: &[u8]) -> String {
    let text = base64::engine::general_purpose::STANDARD.encode(der);
    let lines: Vec<&str> = text.as_bytes().chunks(64).map(|line| std::str::from_utf8(line).unwrap()).collect();
    format!("-----BEGIN {label}-----\n{}\n-----END {label}-----\n", lines.join("\n"))
}

fn spawn(command: &mut Command, log: &Path) -> Process {
    let file = std::fs::File::create(log).unwrap();
    Process(command.stdin(Stdio::null()).stdout(file.try_clone().unwrap()).stderr(file).spawn().unwrap())
}

fn listening(port: u16, log: &Path) {
    let end = Instant::now() + Duration::from_secs(20);
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(Instant::now() < end, "nothing on {port}: {}", std::fs::read_to_string(log).unwrap_or_default());
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn client(source: &str) -> Client {
    let factory = HttpFactory::new(HttpClientConfig::default());
    let options = ClientOptions { header_timeout: Duration::from_secs(15), ..ClientOptions::default() };
    factory.client(&SourceSpec::parse(source).unwrap(), options, None).unwrap()
}

/// The first line of a playlist that names a URL.
fn first_uri(playlist: &str) -> Option<&str> {
    playlist.lines().find(|line| !line.is_empty() && !line.starts_with('#'))
}

/// The playlist, the media playlist it names and the first segment of that,
/// each request carrying the class of the reply that named it. `Ok(None)` while
/// MediaMTX has no segment yet.
async fn segment_of(client: &Client, index: &Url) -> Result<Option<Vec<u8>>, SourceError> {
    let reply = client.get(index, &Request::new(Kind::Playlist)).await?;
    let (mut reference, mut base) = (reply.peer_class(), index.clone());
    let mut text = String::from_utf8(reply.bytes().await?.to_vec()).unwrap();
    if text.contains("#EXT-X-STREAM-INF") {
        base = base.join(first_uri(&text).unwrap()).unwrap();
        let request = Request { reference, ..Request::new(Kind::Playlist) };
        let reply = client.get(&base, &request).await?;
        reference = reply.peer_class();
        text = String::from_utf8(reply.bytes().await?.to_vec()).unwrap();
    }
    let Some(segment) = first_uri(&text) else { return Ok(None) };
    let request = Request { reference, ..Request::new(Kind::Segment) };
    let reply = client.get(&base.join(segment).unwrap(), &request).await?;
    Ok(Some(reply.bytes().await?.to_vec()))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_self_signed_mediamtx_is_read_when_pinned_or_unchecked_and_refused_otherwise() {
    let (Some(server), Some(ffmpeg)) = (mediamtx(), ffmpeg()) else {
        return skip("MediaMTX (OXRTC_MEDIAMTX) or FFmpeg is not available");
    };
    let folder = Folder(std::env::temp_dir().join(format!("oxrtc-hls-tls-{}-{}", std::process::id(), free_port())));
    std::fs::create_dir_all(&folder.0).unwrap();
    let identity = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned()]).unwrap();
    let der = identity.cert.der().to_vec();
    std::fs::write(folder.0.join("cert.pem"), pem("CERTIFICATE", &der)).unwrap();
    std::fs::write(folder.0.join("key.pem"), pem("PRIVATE KEY", &identity.signing_key.serialize_der())).unwrap();

    let (rtsp, hls) = (free_port(), free_port());
    let config = format!(
        "rtspAddress: 127.0.0.1:{rtsp}\nrtspTransports: [tcp]\nrtmp: false\nwebrtc: false\nsrt: false\nmoq: false\n\
         hls: true\nhlsAddress: 127.0.0.1:{hls}\nhlsEncryption: true\nhlsServerKey: key.pem\n\
         hlsServerCert: cert.pem\nhlsVariant: mpegts\nhlsAlwaysRemux: true\nhlsSegmentDuration: 1s\n\
         paths:\n  cam:\n"
    );
    std::fs::write(folder.0.join("mediamtx.yml"), config).unwrap();
    let log = folder.0.join("mediamtx.log");
    let _server = spawn(Command::new(server).arg("mediamtx.yml").current_dir(&folder.0), &log);
    listening(rtsp, &log);
    listening(hls, &log);
    let publish = format!("rtsp://127.0.0.1:{rtsp}/cam");
    let _publisher = spawn(
        Command::new(ffmpeg)
            .args(["-loglevel", "error", "-re", "-f", "lavfi", "-i", "testsrc=size=320x240:rate=25"])
            .args(["-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-g", "25"])
            .args(["-f", "rtsp", "-rtsp_transport", "tcp", &publish]),
        &folder.0.join("ffmpeg.log"),
    );

    let rest = format!("127.0.0.1:{hls}/cam/index.m3u8");
    let index = Url::parse(&format!("https://{rest}")).unwrap();
    let digest: String = Sha256::digest(&der).iter().map(|byte| format!("{byte:02x}")).collect();

    // Pinned, as MediaMTX's `sourceFingerprint` writes it: wait here for the
    // first segment, which the other clients then find at once.
    let pinned = client(&format!("https://{rest}#fingerprint=sha256:{}", digest.to_uppercase()));
    let end = Instant::now() + Duration::from_secs(40);
    let segment = loop {
        let last = match segment_of(&pinned, &index).await {
            Ok(Some(segment)) => break segment,
            other => format!("{other:?}"),
        };
        assert!(Instant::now() < end, "{last}: {}", std::fs::read_to_string(&log).unwrap_or_default());
        tokio::time::sleep(Duration::from_millis(500)).await;
    };
    assert_eq!(segment.first(), Some(&0x47), "an MPEG-TS segment");

    for source in [format!("https://{rest}#insecure"), format!("httpx://{rest}")] {
        let segment = segment_of(&client(&source), &index).await.unwrap().expect("a segment");
        assert_eq!(segment.first(), Some(&0x47), "{source}");
    }

    let other = format!("{}{}", if digest.starts_with('0') { '1' } else { '0' }, &digest[1..]);
    for source in [format!("https://{rest}"), format!("https://{rest}#fingerprint=sha256:{other}")] {
        let why = segment_of(&client(&source), &index).await;
        assert!(why.is_err(), "{source} read a certificate it should refuse");
    }
}
