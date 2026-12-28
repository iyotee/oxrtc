//! go2rtc 1.9.15 as the oracle of HASIMP1: the same `.storage/core.config_entries`
//! file read by go2rtc (`GET /api/hass`) and by [`oxrtc_hass::files`], and the
//! difference between the two is exactly the list of decisions D124 records:
//! the entries both read agree on name and address; the login of the entry is
//! merged here and ignored there; a template is a camera needing Home Assistant
//! here and an address nobody can open there; mjpeg, foscam and the runtime
//! integrations are listed here and invisible there. Skipped when go2rtc is not
//! found (a failure where `OXRTC_NO_SKIP` is set, as in CI).
// Test code: a failed expectation is a panic by design.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use oxrtc_hass::files::{Kind, candidates, read_config_entries};

const REAL: &[u8] = include_bytes!("fixtures/real/core.config_entries");
const SYNTHETIC: &[u8] = include_bytes!("../../../fuzz/seeds/hass_storage/synthetic_entries_only");

struct Go2rtc {
    child: Child,
    dir: PathBuf,
}

impl Drop for Go2rtc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Says why a test skips itself, and fails it where `OXRTC_NO_SKIP` is set (as
/// in CI): a skipped test passes and prints nothing.
fn skip(why: &str) {
    assert!(std::env::var_os("OXRTC_NO_SKIP").is_none(), "{why}: a skip is a failure where OXRTC_NO_SKIP is set");
    eprintln!("SKIP: {why}");
}

fn go2rtc_binary() -> Option<PathBuf> {
    let found = std::env::var_os("OXRTC_GO2RTC").map(PathBuf::from).filter(|path| path.is_file());
    if found.is_none() {
        skip("OXRTC_GO2RTC not found");
    }
    found
}

/// go2rtc serving `file` as the config entries of a Home Assistant directory;
/// the body of its `GET /api/hass`.
fn go2rtc_listing(binary: &Path, file: &[u8], tag: &str) -> serde_json::Value {
    let dir = std::env::temp_dir().join(format!("oxrtc-hass-oracle-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("ha/.storage")).unwrap();
    std::fs::write(dir.join("ha/.storage/core.config_entries"), file).unwrap();
    let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap().local_addr().unwrap().port();
    let ha = dir.join("ha").to_string_lossy().replace('\\', "/");
    let config = format!(
        "api:\n  listen: \"127.0.0.1:{port}\"\nrtsp:\n  listen: \"\"\nwebrtc:\n  listen: \"\"\nsrtp:\n  listen: \"\"\nhass:\n  config: \"{ha}\"\n"
    );
    std::fs::write(dir.join("go2rtc.yaml"), config).unwrap();
    let child = Command::new(binary)
        .arg("-config")
        .arg(dir.join("go2rtc.yaml"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let guard = Go2rtc { child, dir };
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(body) = get(port, "/api/hass") {
            drop(guard);
            return serde_json::from_str(&body).unwrap();
        }
        assert!(Instant::now() < deadline, "go2rtc did not answer /api/hass");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The body of a 200 answer to `GET path`, by hand over a TCP connection.
fn get(port: u16, path: &str) -> Option<String> {
    let mut stream =
        TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, port)), Duration::from_millis(500)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    stream.write_all(format!("GET {path} HTTP/1.0\r\nHost: x\r\n\r\n").as_bytes()).ok()?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).ok()?;
    let (head, body) = answer.split_once("\r\n\r\n")?;
    head.starts_with("HTTP/1.0 200").then(|| body.to_owned())
}

fn location(listing: &serde_json::Value, name: &str) -> Option<String> {
    let sources = listing["sources"].as_array().unwrap();
    sources.iter().find(|s| s["name"] == name).map(|s| s["location"].as_str().unwrap_or_default().to_owned())
}

fn names(listing: &serde_json::Value) -> Vec<String> {
    listing["sources"].as_array().unwrap().iter().map(|s| s["name"].as_str().unwrap().to_owned()).collect()
}

#[test]
fn the_real_file_is_read_the_same() {
    let Some(binary) = go2rtc_binary() else { return };
    let theirs = go2rtc_listing(&binary, REAL, "real");
    let ours = candidates(&read_config_entries(REAL).unwrap().items, &[], &[]);
    assert_eq!(names(&theirs), ours.iter().map(|c| c.title.clone()).collect::<Vec<_>>());
    let Kind::Static { spec, .. } = &ours[0].kind else { panic!("{:?}", ours[0]) };
    // The same address; ours adds the transport the entry names (the camera is
    // set up to be read over TCP).
    assert_eq!(location(&theirs, "127_0_0_1").unwrap(), spec.base());
    assert_eq!(spec.fragment("transport"), Some("tcp"));
}

#[test]
fn the_differences_are_the_ones_the_decision_lists() {
    let Some(binary) = go2rtc_binary() else { return };
    let theirs = go2rtc_listing(&binary, SYNTHETIC, "synthetic");
    let ours = candidates(&read_config_entries(SYNTHETIC).unwrap().items, &[], &[]);
    let ours_named = |name: &str| ours.iter().find(|c| c.title == name).unwrap();
    // go2rtc reads the generic entries and nothing else of this file.
    // go2rtc lists from a map: its order changes from one run to the next.
    let mut theirs_names = names(&theirs);
    theirs_names.sort();
    assert_eq!(theirs_names, ["Porch", "Still", "Tpl"]);
    // The login of the entry: go2rtc ignores it, Home Assistant and oxrtc put it in.
    assert_eq!(location(&theirs, "Porch").as_deref(), Some("rtsp://10.0.0.5/s1"));
    let Kind::Static { spec, .. } = &ours_named("Porch").kind else { panic!() };
    assert_eq!(spec.base(), "rtsp://user:PASSWORD@10.0.0.5/s1");
    // A template: go2rtc hands the text on as an address, nobody can open it.
    assert_eq!(location(&theirs, "Tpl").as_deref(), Some("rtsp://{{ states('sensor.ip') }}/s"));
    assert!(matches!(ours_named("Tpl").kind, Kind::NeedsLive(_)));
    // A still image only: go2rtc has nothing, oxrtc asks for the picture again and again.
    assert_eq!(location(&theirs, "Still").as_deref(), Some(""));
    assert!(matches!(ours_named("Still").kind, Kind::Static { shape: oxrtc_hass::files::Shape::Snapshot, .. }));
    // What go2rtc does not list at all.
    for name in ["Yard", "Hall", "Door"] {
        assert!(!names(&theirs).contains(&name.to_owned()));
        assert!(!matches!(ours_named(name).kind, Kind::Unsupported(_)), "{name}");
    }
}
