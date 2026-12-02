//! Harness of the fuzz target `source_spec` (`fuzz/`) and of the property
//! tests that run the same code on stable (`fuzzing_tests.rs`): the options of
//! a camera source, read from any text.
//!
//! Returns `Err` naming the invariant that broke; a panic is a defect by itself.

use std::time::Duration;

use oxrtc_core::{SourceSpec, SpecError};

use crate::options::{ClientTransport, Transport};
use crate::target::{self, Defaults, Target};

/// A password that no refusal, no listing and no debug text may repeat.
const SECRET: &str = "hunter2zz";

const SCHEMES: [&str; 4] = ["rtsp", "rtsps", "rtspx", "rtsq"];

/// Any text as the options of a camera source, once as a whole spec and once
/// after a URL with a password, for each scheme this client reads and each
/// default transport.
///
/// Read, a source is a camera or our own relay or is refused with a message
/// that is bounded and never repeats the password; a camera's stall timeout is
/// within `#timeout`'s range, its URL carries no user information, `#verify`
/// is only ever on for an `rtsps` camera, `rtspx` is TLS with the scheme
/// `rtsps` once read, and only a transport this client does is accepted.
pub fn camera_source(data: &[u8]) -> Result<(), String> {
    let Ok(text) = std::str::from_utf8(data) else { return Ok(()) };
    let defaults = |transport| Defaults { stall_timeout: Duration::from_secs(15), transport };
    if let Ok(spec) = SourceSpec::parse(text) {
        let _ = target::parse(&spec, &[8554], defaults(ClientTransport::Tcp));
    }
    for scheme in SCHEMES {
        let raw = format!("{scheme}://user:{SECRET}@camera.example:554/live#{text}");
        let Ok(spec) = SourceSpec::parse(&raw) else { continue };
        for transport in [ClientTransport::Tcp, ClientTransport::Udp, ClientTransport::Multicast, ClientTransport::Auto]
        {
            match target::parse(&spec, &[8554], defaults(transport)) {
                Ok(Target::Camera(camera)) => {
                    if format!("{camera:?}").contains(SECRET) {
                        return Err("the password is in the debug text of a camera".into());
                    }
                    if camera.url.password().is_some() || !camera.url.username().is_empty() {
                        return Err("the camera's URL kept its user information".into());
                    }
                    if !(1..=3600).contains(&camera.stall_timeout.as_secs()) {
                        return Err(format!("a stall timeout of {:?}", camera.stall_timeout));
                    }
                    if camera.verify && camera.scheme != "rtsps" {
                        return Err(format!("#verify on for a {} source", camera.scheme));
                    }
                    if camera.tls != matches!(camera.scheme, "rtsps" | "rtspx") {
                        return Err(format!("tls is {} for {}", camera.tls, camera.scheme));
                    }
                    if camera.scheme == "rtspx" && camera.url.scheme() != "rtsps" {
                        return Err("rtspx is not named rtsps once read".into());
                    }
                    if camera.transport != Transport::Rtp(ClientTransport::Tcp) {
                        return Err(format!("{:?} accepted before it is done", camera.transport));
                    }
                }
                Ok(Target::Loopback { .. }) => {}
                Err(error) => {
                    let said = error.to_string();
                    if said.contains(SECRET) {
                        return Err(format!("the password is in a refusal: {said}"));
                    }
                    if said.len() > 400 {
                        return Err(format!("a refusal of {} bytes", said.len()));
                    }
                    if !matches!(error, SpecError::Invalid(_) | SpecError::Unsupported(_)) {
                        return Err(format!("an unexpected refusal: {error:?}"));
                    }
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "fuzzing_tests.rs"]
mod tests;
