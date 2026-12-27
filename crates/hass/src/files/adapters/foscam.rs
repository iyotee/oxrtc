//! The `foscam` camera: the RTSP address its integration builds from the
//! entry's own data.
//!
//! Verified against `components/foscam/camera.py`: `stream_source` (lines
//! 121-128) is `rtsp://<quote(username)>:<quote(password)>@<host>:<rtsp_port>/video<stream>`
//! and nothing at all when `rtsp_port` is 0 (line 76: the camera then has no
//! stream feature); `stream` is `Main` or `Sub` (`config_flow.py` line 26).
//! The entry's `data` holds `host`, `port`, `username`, `password`, `stream`
//! and `rtsp_port`. go2rtc does not import the domain.

use oxrtc_core::spec::SourceSpec;

use super::Built;
use super::url::quote;
use crate::files::{ConfigEntry, Shape};

pub(super) fn build(entry: &ConfigEntry) -> Built {
    let Some(host) = entry.text("host") else {
        return Built::Unsupported("the entry has no host".to_owned());
    };
    // A host is a name or an address: nothing that would end the authority.
    if !host.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b':' | b'[' | b']')) {
        return Built::Unsupported("the host of the entry is not an address".to_owned());
    }
    let host = if host.contains(':') && !host.starts_with('[') { format!("[{host}]") } else { host.to_owned() };
    let port = match entry.integer("rtsp_port") {
        Some(port) if (1..=65_535).contains(&port) => port,
        Some(0) => return Built::Unsupported("rtsp_port is 0: the camera is set up without a stream".to_owned()),
        _ => return Built::Unsupported("the entry has no usable rtsp_port".to_owned()),
    };
    let stream = entry.text("stream").unwrap_or("Main");
    if !stream.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Built::Unsupported("the stream of the entry is not Main or Sub".to_owned());
    }
    let login = match (entry.text("username"), entry.text("password")) {
        (Some(user), Some(password)) => format!("{}:{}@", quote(user), quote(password)),
        (Some(user), None) => format!("{}@", quote(user)),
        _ => String::new(),
    };
    match SourceSpec::parse(&format!("rtsp://{login}{host}:{port}/video{stream}")) {
        Ok(spec) => Built::Static { spec, shape: Shape::Stream },
        Err(error) => Built::Unsupported(format!("the address of the entry is not a usable source ({error})")),
    }
}
