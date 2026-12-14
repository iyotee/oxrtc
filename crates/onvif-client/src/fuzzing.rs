//! Harness of the fuzz target `onvif_source_spec` (`fuzz/`) and of the
//! property tests that run the same code on stable (`fuzzing_tests.rs`): the
//! text of an `onvif://` source, and the address a camera answers for it.
//!
//! Returns `Err` naming the invariant that broke; a panic is a defect by itself.

use oxrtc_core::SourceSpec;
use url::Url;

use crate::spec::{MAX_TOKEN_LEN, OnvifTarget, Selector};
use crate::uri;

/// A password that no debug text, no redacted form and no refusal may repeat.
const SECRET: &str = "hunter2zz";

/// Any text as the options of an `onvif://` source (after an address with a
/// password), as a whole spec on its own, and as the address a camera
/// answers for such a source.
///
/// Read, a source is a device address without user information, a profile
/// choice within bounds, and a debug text that never shows the password.
/// Finished with a camera's answer, it is an `rtsp`, `rtsps`, `http` or
/// `https` source on the host the user wrote (or the camera's own port and
/// path on it), whose redacted form never shows the password.
pub fn onvif_source(data: &[u8]) -> Result<(), String> {
    let Ok(text) = std::str::from_utf8(data) else { return Ok(()) };
    if let Ok(spec) = SourceSpec::parse(text) {
        let _ = OnvifTarget::parse(&spec);
    }
    for scheme in ["onvif", "onvifs"] {
        for raw in [
            format!("{scheme}://admin:{SECRET}@camera.example:8000/onvif/device_service#{text}"),
            format!("{scheme}://admin:{SECRET}@camera.example?subtype={text}"),
            format!("{scheme}://admin:{SECRET}@[fe80::1]:80#profile={text}"),
        ] {
            let Ok(spec) = SourceSpec::parse(&raw) else { continue };
            let Ok(target) = OnvifTarget::parse(&spec) else { continue };
            if format!("{target:?}").contains(SECRET) {
                return Err("the password is in the debug text of a target".into());
            }
            let device = target.device_url();
            if device.password().is_some() || !device.username().is_empty() {
                return Err("the device address kept its user information".into());
            }
            if !matches!(device.scheme(), "http" | "https") || (device.scheme() == "https") != (scheme == "onvifs") {
                return Err(format!("the device is reached over {} for {scheme}", device.scheme()));
            }
            match &target.selector {
                Selector::Token(token) if token.len() > MAX_TOKEN_LEN => {
                    return Err(format!("a token of {} bytes", token.len()));
                }
                _ => {}
            }
            if target.verify && scheme != "onvifs" {
                return Err("#verify on for a plain device".into());
            }
            for answered in
                [text, &format!("rtsp://{text}"), &format!("http://{text}/x"), &format!("rtsps://h:1/{text}")]
            {
                finished_invariants(&target, answered)?;
            }
        }
    }
    Ok(())
}

fn finished_invariants(target: &OnvifTarget, answered: &str) -> Result<(), String> {
    let Ok(done) = uri::finish(target, answered) else { return Ok(()) };
    if !matches!(done.spec.scheme(), "rtsp" | "rtsps" | "http" | "https") {
        return Err(format!("a {} source followed", done.spec.scheme()));
    }
    if done.spec.redacted().contains(SECRET) {
        return Err("the password is in the redacted form of a resolved source".into());
    }
    let followed = Url::parse(done.spec.base()).map_err(|e| format!("the resolved source is not a URL: {e}"))?;
    let device_host = target.device_url().host_str().unwrap_or_default();
    if !followed.host_str().unwrap_or_default().eq_ignore_ascii_case(device_host) {
        return Err(format!("the host {:?} was followed, the device is {device_host:?}", followed.host_str()));
    }
    if followed.username() != "admin" && !followed.username().is_empty() {
        return Err("a user name that is not the user's".into());
    }
    Ok(())
}

#[cfg(test)]
#[path = "fuzzing_tests.rs"]
mod tests;
