//! Starting and stopping in-process: what is refused before anything is
//! served, and how long a stop takes.
#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::time::{Duration, Instant};

use oxrtc::{App, StartError};
use oxrtc_api::config::{Config, parse};

fn config(api: &str, rtsp: &str, webrtc: &str, extra: &str) -> Config {
    let text = format!(
        "api:\n  listen: \"{api}\"\n  username: \"u\"\n  password: \"p\"\n\
         rtsp:\n  listen: \"{rtsp}\"\nwebrtc:\n  listen: \"{webrtc}\"\n{extra}"
    );
    parse(&text).unwrap().0
}

const ANY: &str = "127.0.0.1:0";

#[tokio::test]
async fn a_port_in_use_is_an_error_naming_the_address() {
    let taken = std::net::TcpListener::bind(ANY).unwrap();
    let addr = taken.local_addr().unwrap();
    for (api, rtsp) in [(addr.to_string(), ANY.to_owned()), (ANY.to_owned(), addr.to_string())] {
        let error = App::start(&config(&api, &rtsp, ANY, ""), None).await.unwrap_err();
        let StartError::Bind { addr: failed, .. } = &error else { panic!("{error}") };
        assert_eq!(*failed, addr);
        assert!(error.to_string().contains(&addr.to_string()), "{error}");
    }
    let udp = std::net::UdpSocket::bind(ANY).unwrap();
    let busy = udp.local_addr().unwrap();
    let error = App::start(&config(ANY, ANY, &busy.to_string(), ""), None).await.unwrap_err();
    assert!(error.to_string().contains(&busy.to_string()) && error.to_string().contains("webrtc.listen"), "{error}");
}

#[tokio::test]
async fn the_api_needs_credentials_unless_explicitly_opened() {
    let text = format!("api:\n  listen: \"{ANY}\"\nrtsp:\n  listen: \"{ANY}\"\nwebrtc:\n  listen: \"{ANY}\"\n");
    let open = parse(&text).unwrap().0;
    let error = App::start(&open, None).await.unwrap_err();
    assert!(matches!(error, StartError::Config(_)), "{error}");
    assert!(error.to_string().contains("api.username"), "{error}");
    let opened = parse(&text.replace("api:\n", "api:\n  allow_unauthenticated: true\n")).unwrap().0;
    assert!(opened.api.allow_unauthenticated);
    let app = App::start(&opened, None).await.unwrap();
    assert!(app.shutdown().await);
}

/// `rtsp.client.transport` is the default of every camera source: one this
/// client does not do yet would refuse them one by one while the server ran,
/// so the start is refused naming the step, as `rtsp.transports` does.
#[tokio::test]
async fn a_client_transport_that_is_not_done_yet_stops_the_start() {
    for (name, step) in [("auto", "F13C3"), ("automatic", "F13C3"), ("multicast", "F13C4")] {
        let text = format!(
            "api:\n  listen: \"{ANY}\"\n  username: \"u\"\n  password: \"p\"\nwebrtc:\n  listen: \"{ANY}\"\n\
             rtsp:\n  listen: \"{ANY}\"\n  client:\n    transport: {name}\n"
        );
        let error = App::start(&parse(&text).unwrap().0, None).await.unwrap_err();
        assert!(matches!(error, StartError::Config(_)), "{name}: {error}");
        let said = error.to_string();
        assert!(said.contains("rtsp.client.transport") && said.contains(step), "{name}: {said}");
    }
    // tcp and udp (F13C2) are done: the server starts on either.
    for name in ["tcp", "udp"] {
        let done = format!(
            "api:\n  listen: \"{ANY}\"\n  username: \"u\"\n  password: \"p\"\nwebrtc:\n  listen: \"{ANY}\"\n\
             rtsp:\n  listen: \"{ANY}\"\n  client:\n    transport: {name}\n"
        );
        let app = App::start(&parse(&done).unwrap().0, None).await.unwrap();
        assert!(app.shutdown().await, "{name}");
    }
}

#[tokio::test]
async fn a_bad_listen_address_is_refused_before_binding() {
    let error = App::start(&config(ANY, "8554", ANY, ""), None).await.unwrap_err();
    assert!(error.to_string().starts_with("rtsp.listen"), "{error}");
    let error = App::start(&config("", ANY, ANY, ""), None).await.unwrap_err();
    assert!(error.to_string().contains("api.listen"), "{error}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_stream_does_not_stop_the_others() {
    let streams = "streams:\n  a: [\"rtsp://user:hunter2@127.0.0.1:9/x\"]\n  bad: [\"exec:calc\"]\n  \
                   worse: [\"echo:hi\"]\n  c: [\"ffmpeg:a#video=h264\"]\n  d: [\"rtsp://127.0.0.1:1/a?video\"]\n";
    let app = App::start(&config(ANY, ANY, ANY, streams), None).await.unwrap();
    let mut names: Vec<String> = app.hub().streams().iter().map(|s| s.name().to_owned()).collect();
    names.sort();
    assert_eq!(names, ["a", "c", "d"]);
    assert!(app.shutdown().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_loopback_url_on_our_own_port_is_read_in_process() {
    // The RTSP port is only known once bound: the rtsp factory is set after
    // it. A loopback URL on that port is an in-process read, so naming the
    // stream itself is a self-reference and refused; on another port it is
    // a camera like any other. The port is drawn where the system hands out
    // none (`common::free_tcp_port`): taken from a bind to port 0 and let go,
    // it was handed to another test of this file in between in the Windows
    // job of f5f35f1 (`rtsp.listen` on 127.0.0.1:61361, os error 10048).
    let port = common::free_tcp_port();
    let streams = format!(
        "streams:\n  loop: [\"rtsp://127.0.0.1:{port}/loop?video\"]\n  other: [\"rtsp://127.0.0.1:{}/other?video\"]\n",
        port.wrapping_add(1).max(1)
    );
    let app = App::start(&config(ANY, &format!("127.0.0.1:{port}"), ANY, &streams), None).await.unwrap();
    assert_eq!(app.addresses().rtsp.port(), port);
    assert!(app.hub().get("loop").is_none(), "our own URL naming itself is a self-reference");
    assert!(app.hub().get("other").is_some(), "another port is a camera");
    assert!(app.shutdown().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_ends_every_listener_well_within_the_deadline() {
    let app = App::start(&config(ANY, ANY, ANY, ""), None).await.unwrap();
    let addrs = app.addresses();
    assert!(tokio::net::TcpStream::connect(addrs.api).await.is_ok());
    assert!(tokio::net::TcpStream::connect(addrs.rtsp).await.is_ok());
    let started = Instant::now();
    assert!(app.shutdown().await, "every task ended within the deadline");
    assert!(started.elapsed() < Duration::from_secs(4), "{:?}", started.elapsed());
    // The listeners are closed: binding the same ports works again.
    assert!(std::net::TcpListener::bind(addrs.api).is_ok());
    assert!(std::net::TcpListener::bind(addrs.rtsp).is_ok());
    assert!(std::net::UdpSocket::bind(addrs.webrtc).is_ok());
}

/// "Stopped" is said once the WebRTC port is free, and not before. The API's
/// state holds the WebRTC server (it answers `POST /api/webrtc`), and every
/// API connection still being served holds that state: one whose request is
/// in flight past the API's grace, and, for an instant, one that has just
/// ended (CI's arm64 runner lost that instant twice on
/// `shutdown_ends_every_listener_well_within_the_deadline`, and one run in 300
/// here). The stop waited for the tasks it tracks and for the WebRTC server's
/// own, and said "every task ended" while such a connection kept the UDP
/// socket bound.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_says_stopped_only_once_the_webrtc_port_is_free() {
    use tokio::io::AsyncWriteExt;
    let app = App::start(&config(ANY, ANY, ANY, ""), None).await.unwrap();
    let addrs = app.addresses();
    // A request whose head never ends: in flight for as long as the API
    // reads a head, longer than the stop's deadline.
    let mut slow = tokio::net::TcpStream::connect(addrs.api).await.unwrap();
    slow.write_all(b"GET /api HTTP/1.1\r\nHost: x\r\n").await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let started = Instant::now();
    let stopped = app.shutdown().await;
    let free = std::net::UdpSocket::bind(addrs.webrtc).is_ok();
    assert!(!stopped || free, "said stopped while the WebRTC port is still bound");
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
    drop(slow);
}

/// Whether the server closes `stream` within two seconds, without answering.
async fn closed(stream: &mut tokio::net::TcpStream) -> bool {
    use tokio::io::AsyncReadExt;
    let mut buf = [0u8; 256];
    matches!(tokio::time::timeout(Duration::from_secs(2), stream.read(&mut buf)).await, Ok(Ok(0) | Err(_)))
}

/// R9: the oxrtc-only per-address keys reach the listeners. One connection
/// per address on the API and the RTSP server: a second one from 127.0.0.1
/// is closed on accept, the first is still served.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_per_address_keys_limit_the_listeners() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let text = format!(
        "api:\n  listen: \"{ANY}\"\n  username: \"u\"\n  password: \"p\"\n  max_connections_per_ip: 1\n\
         rtsp:\n  listen: \"{ANY}\"\n  max_connections_per_ip: 1\nwebrtc:\n  listen: \"{ANY}\"\n  max_sessions_per_ip: 1\n"
    );
    let app = App::start(&parse(&text).unwrap().0, None).await.unwrap();
    let addrs = app.addresses();
    for addr in [addrs.api, addrs.rtsp] {
        let mut first = tokio::net::TcpStream::connect(addr).await.unwrap();
        // Served first, so that the second is accepted while the first is held.
        let request: &[u8] = if addr == addrs.api {
            b"GET /api HTTP/1.1\r\nHost: x\r\nAuthorization: Basic dTpw\r\n\r\n"
        } else {
            b"OPTIONS * RTSP/1.0\r\nCSeq: 1\r\n\r\n"
        };
        first.write_all(request).await.unwrap();
        let mut buf = [0u8; 512];
        let n = tokio::time::timeout(Duration::from_secs(5), first.read(&mut buf)).await.unwrap().unwrap();
        assert!(n > 0 && buf[..n].windows(4).any(|w| w == b" 200"), "{addr}: {}", String::from_utf8_lossy(&buf[..n]));
        let mut second = tokio::net::TcpStream::connect(addr).await.unwrap();
        assert!(closed(&mut second).await, "{addr}: a second connection from 127.0.0.1 was kept");
        first.write_all(request).await.unwrap();
        let n = tokio::time::timeout(Duration::from_secs(5), first.read(&mut buf)).await.unwrap().unwrap();
        assert!(n > 0, "{addr}: the first connection is still served");
    }
    assert!(app.shutdown().await);
}

/// D83: the total of each listener is the file's, not a fixed 256. With two
/// connections in all, a third is closed on accept by the RTSP server, and
/// waits on the API until a place is free, although its address may hold more.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_total_connection_keys_limit_the_listeners() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let text = format!(
        "api:\n  listen: \"{ANY}\"\n  username: \"u\"\n  password: \"p\"\n  max_connections: 2\n\
         rtsp:\n  listen: \"{ANY}\"\n  max_connections: 2\nwebrtc:\n  listen: \"{ANY}\"\n"
    );
    let app = App::start(&parse(&text).unwrap().0, None).await.unwrap();
    let addrs = app.addresses();
    let get: &[u8] = b"GET /api HTTP/1.1\r\nHost: x\r\nAuthorization: Basic dTpw\r\n\r\n";
    let options: &[u8] = b"OPTIONS * RTSP/1.0\r\nCSeq: 1\r\n\r\n";
    let mut held = Vec::new();
    for (addr, request) in [(addrs.api, get), (addrs.rtsp, options)] {
        for _ in 0..2 {
            let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
            served(&mut stream, request).await;
            held.push(stream);
        }
    }
    let mut third = tokio::net::TcpStream::connect(addrs.rtsp).await.unwrap();
    assert!(closed(&mut third).await, "a third RTSP connection was kept");
    let mut third = tokio::net::TcpStream::connect(addrs.api).await.unwrap();
    third.write_all(get).await.unwrap();
    let mut buf = [0u8; 512];
    let early = tokio::time::timeout(Duration::from_millis(500), third.read(&mut buf)).await;
    assert!(early.is_err(), "a third API connection was answered over the total: {early:?}");
    drop(held.remove(0));
    let n = tokio::time::timeout(Duration::from_secs(5), third.read(&mut buf)).await.unwrap().unwrap();
    assert!(n > 0 && buf[..n].windows(4).any(|w| w == b" 200"), "the freed place was not given to the waiting one");
    assert!(app.shutdown().await);
}

/// Sends `request` and waits for its `200`.
async fn served(stream: &mut tokio::net::TcpStream, request: &[u8]) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    stream.write_all(request).await.unwrap();
    let mut buf = [0u8; 512];
    let n = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buf)).await.unwrap().unwrap();
    assert!(n > 0 && buf[..n].windows(4).any(|w| w == b" 200"), "{}", String::from_utf8_lossy(&buf[..n]));
}

#[tokio::test]
async fn the_stream_limits_of_the_file_hold_in_the_running_server() {
    let text = format!(
        "api:\n  listen: \"{ANY}\"\n  username: \"u\"\n  password: \"p\"\n  max_streams: 2\n  gop_cache_mib: 16\n\
         rtsp:\n  listen: \"{ANY}\"\n  queue_max_seconds: 30\nwebrtc:\n  listen: \"{ANY}\"\n\
         streams:\n  a: [\"rtsp://127.0.0.1:9/a\"]\n  b: [\"rtsp://127.0.0.1:9/b\"]\n  c: [\"rtsp://127.0.0.1:9/c\"]\n"
    );
    let app = App::start(&parse(&text).unwrap().0, None).await.unwrap();
    let limits = app.hub().limits();
    assert_eq!((limits.max_streams, limits.gop_cache_bytes), (2, 16 << 20));
    assert_eq!(limits.recorder_queue.max_age, Duration::from_secs(30));
    assert_eq!(app.hub().len(), 2, "the third stream is over api.max_streams");
    assert!(app.shutdown().await);
}

/// openIVR's installer reads a media server's version as the word after
/// `version` in what `-version` prints (`install.py`, `version (\S+)`), as
/// go2rtc prints it: `go2rtc version 1.9.15 windows/amd64`.
#[test]
fn dash_version_prints_the_version_after_the_word_version() {
    for flag in ["-version", "--version"] {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_oxrtc")).arg(flag).output().unwrap();
        assert!(out.status.success(), "{flag}: {out:?}");
        let text = String::from_utf8(out.stdout).unwrap();
        let after = text.split_once("version ").map(|(_, rest)| rest.split_whitespace().next().unwrap_or_default());
        assert_eq!(after, Some(oxrtc::VERSION), "{flag}: {text:?}");
        assert!(text.starts_with("oxrtc "), "the release script's check: {text:?}");
    }
}
