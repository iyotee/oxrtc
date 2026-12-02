//! The UDP listener against the real sender of the MPEG-TS family: FFmpeg
//! writing MPEG-TS to `udp://`, over loopback and over a multicast group of
//! this host's interface, and the stream read back by ffprobe.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use oxrtc_net::{Interface, UdpListener, UdpSpec, host_interfaces};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::time::timeout;

const FFMPEG_DIR: &str = "C:/ProgramData/chocolatey/lib/ffmpeg/tools/ffmpeg/bin";

fn tool(name: &str) -> Option<PathBuf> {
    let var = format!("OXRTC_{}", name.to_uppercase());
    let path =
        std::env::var_os(&var).map(PathBuf::from).unwrap_or_else(|| PathBuf::from(format!("{FFMPEG_DIR}/{name}.exe")));
    if path.is_file() { Some(path) } else { which(name) }
}

fn which(name: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths)
        .flat_map(|dir| [dir.join(name), dir.join(format!("{name}.exe"))])
        .find(|candidate| candidate.is_file())
}

/// Skips where a program is missing, and fails where `OXRTC_NO_SKIP` is set
/// (CI installs FFmpeg, so a skip there is a wrong path).
fn skip(why: &str) {
    assert!(std::env::var_os("OXRTC_NO_SKIP").is_none(), "{why}: a skip is a failure where OXRTC_NO_SKIP is set");
    eprintln!("SKIP: {why}");
}

/// FFmpeg encoding two seconds of a test picture as MPEG-2 in MPEG-TS to `url`.
fn sender(ffmpeg: &PathBuf, url: &str) -> Command {
    let mut command = Command::new(ffmpeg);
    command
        .args(["-hide_banner", "-loglevel", "error", "-re", "-f", "lavfi", "-i", "testsrc2=size=320x240:rate=25"])
        .args(["-t", "2", "-c:v", "mpeg2video", "-b:v", "1M", "-flush_packets", "1", "-f", "mpegts", url])
        .stdin(Stdio::null())
        .kill_on_drop(true);
    command
}

/// Reads datagrams until none comes for a second.
async fn collect(listener: &mut UdpListener) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    // The first datagram may take FFmpeg a moment to start.
    let mut wait = Duration::from_secs(15);
    while let Ok(got) = timeout(wait, listener.recv()).await {
        out.push(got.unwrap().data.to_vec());
        wait = Duration::from_secs(1);
    }
    out
}

/// What ffprobe says the bytes are: the codec of their one stream.
async fn probe(ffprobe: &PathBuf, bytes: &[u8]) -> String {
    let mut child = Command::new(ffprobe)
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=codec_name",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
            "-f",
            "mpegts",
            "-i",
            "pipe:0",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let data = bytes.to_vec();
    let feed = tokio::spawn(async move {
        let _ = stdin.write_all(&data).await;
    });
    let output = child.wait_with_output().await.unwrap();
    let _ = feed.await;
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .to_owned()
}

fn check_transport_stream(datagrams: &[Vec<u8>]) {
    assert!(datagrams.len() > 20, "FFmpeg's two seconds are more than {} datagrams", datagrams.len());
    for datagram in datagrams {
        assert_eq!(datagram.len() % 188, 0, "an MPEG-TS datagram holds whole 188-byte packets: {}", datagram.len());
        assert!(
            datagram.chunks(188).all(|packet| packet.first() == Some(&0x47)),
            "every packet starts with its sync byte"
        );
    }
}

#[tokio::test]
async fn ffmpeg_mpegts_over_unicast_arrives_whole_and_ffprobe_reads_it() {
    let (Some(ffmpeg), Some(ffprobe)) = (tool("ffmpeg"), tool("ffprobe")) else { return skip("ffmpeg or ffprobe") };
    let mut listener =
        UdpListener::bind(UdpSpec::new(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0))).await.unwrap();
    let port = listener.local_addr().port();
    let mut child = sender(&ffmpeg, &format!("udp://127.0.0.1:{port}?pkt_size=1316")).spawn().unwrap();
    let datagrams = collect(&mut listener).await;
    let status = child.wait().await.unwrap();
    assert!(status.success(), "{status}");
    check_transport_stream(&datagrams);
    let stats = listener.stats();
    assert_eq!(usize::try_from(stats.datagrams).unwrap(), datagrams.len());
    assert_eq!((stats.filtered, stats.empty, stats.oversized), (0, 0, 0));
    assert_eq!(probe(&ffprobe, &datagrams.concat()).await, "mpeg2video");
}

#[tokio::test]
async fn ffmpeg_with_a_source_filter_is_taken_and_a_stranger_is_not() {
    let Some(ffmpeg) = tool("ffmpeg") else { return skip("ffmpeg") };
    let stranger = IpAddr::V4(Ipv4Addr::new(127, 0, 0, 9));
    let mut listener =
        UdpListener::bind(UdpSpec { source: Some(stranger), ..UdpSpec::new("127.0.0.1:0".parse().unwrap()) })
            .await
            .unwrap();
    let port = listener.local_addr().port();
    // FFmpeg sends from 127.0.0.1: not the sender the listener wants.
    let mut child = sender(&ffmpeg, &format!("udp://127.0.0.1:{port}?pkt_size=1316")).spawn().unwrap();
    let got = timeout(Duration::from_secs(4), listener.recv()).await;
    assert!(got.is_err(), "nothing from another sender");
    child.wait().await.unwrap();
    assert!(listener.stats().filtered > 20, "{:?}", listener.stats());
    assert_eq!(listener.stats().datagrams, 0);
}

#[tokio::test]
async fn ffmpeg_mpegts_to_a_multicast_group_arrives_on_this_hosts_interface() {
    let (Some(ffmpeg), Some(ffprobe)) = (tool("ffmpeg"), tool("ffprobe")) else { return skip("ffmpeg or ffprobe") };
    let Some(host) = host_interfaces().unwrap().into_iter().find_map(|e| match e.ip {
        IpAddr::V4(ip) if e.up && !e.loopback && !ip.is_link_local() => Some(ip),
        _ => None,
    }) else {
        return eprintln!("SKIP: no multicast-capable interface");
    };
    let group = IpAddr::V4(Ipv4Addr::new(239, 255, 42, 17));
    let mut listener = UdpListener::bind(UdpSpec {
        interface: Interface::Addr(IpAddr::V4(host)),
        ..UdpSpec::new(SocketAddr::new(group, 0))
    })
    .await
    .unwrap();
    let port = listener.local_addr().port();
    let mut child =
        sender(&ffmpeg, &format!("udp://239.255.42.17:{port}?pkt_size=1316&localaddr={host}&ttl=1")).spawn().unwrap();
    let datagrams = collect(&mut listener).await;
    child.wait().await.unwrap();
    check_transport_stream(&datagrams);
    assert_eq!(probe(&ffprobe, &datagrams.concat()).await, "mpeg2video");
}
