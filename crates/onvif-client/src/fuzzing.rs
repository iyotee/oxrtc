//! Harness of the fuzz target `onvif_source_spec` (`fuzz/`) and of the
//! property tests that run the same code on stable (`fuzzing_tests.rs`): the
//! text of an `onvif://` source, and the address a camera answers for it.
//!
//! Returns `Err` naming the invariant that broke; a panic is a defect by itself.

use oxrtc_core::SourceSpec;
use url::Url;

use crate::source::Resolved;
use crate::spec::{HostPolicy, MAX_TOKEN_LEN, OnvifTarget, Selector};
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
    check_finished(target, &Resolved::new(answered))
}

/// The rules every finished address obeys, whatever the policy and the
/// camera: an allowed scheme, the host the policy allows, only the user's
/// credential, and nothing secret in the redacted form.
fn check_finished(target: &OnvifTarget, answer: &Resolved) -> Result<(), String> {
    let Ok(done) = uri::finish(target, answer) else { return Ok(()) };
    if !matches!(done.spec.scheme(), "rtsp" | "rtsps" | "http" | "https") {
        return Err(format!("a {} source followed", done.spec.scheme()));
    }
    if done.spec.redacted().contains(SECRET) {
        return Err("the password is in the redacted form of a resolved source".into());
    }
    let followed = Url::parse(done.spec.base()).map_err(|e| format!("the resolved source is not a URL: {e}"))?;
    let host = followed.host_str().unwrap_or_default();
    let device_host = target.device_url().host_str().unwrap_or_default();
    let allowed = match &target.host {
        HostPolicy::Keep => true,
        HostPolicy::Named(name) => host.eq_ignore_ascii_case(name),
        HostPolicy::Device => {
            host.eq_ignore_ascii_case(device_host)
                || host
                    .trim_matches(['[', ']'])
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| answer.device_addrs.iter().any(|known| known.to_canonical() == ip.to_canonical()))
        }
    };
    if !allowed {
        return Err(format!("the host {host:?} was followed under {:?}, the device is {device_host:?}", target.host));
    }
    if followed.username() != "admin" && !followed.username().is_empty() {
        return Err("a user name that is not the user's".into());
    }
    if followed.password().is_some() && followed.username() != "admin" {
        return Err("a password without the user's name".into());
    }
    // What the stream's driver reads back from the user information is what the user wrote.
    if let (Some(credentials), Some(password)) = (target.credentials(), followed.password()) {
        let read = percent_encoding::percent_decode_str(password).decode_utf8_lossy();
        if read != credentials.password() {
            return Err("the password the stream reads is not the one the user wrote".into());
        }
    }
    if done.spec.expose().len() > uri::MAX_URI_LEN + 1024 {
        return Err("a resolved source far longer than the address it was made from".into());
    }
    Ok(())
}

/// Any text as the stream address a camera answers, for every host policy,
/// with and without the addresses the device's name resolves to, and any
/// text as the `#host=` of the source that asks for it.
///
/// The invariants are those of [`check_finished`]: whatever the camera
/// answers, the scheme is one of four, the host is the policy's, and the
/// credential is the user's alone.
pub fn stream_uri(data: &[u8]) -> Result<(), String> {
    let Ok(text) = std::str::from_utf8(data) else { return Ok(()) };
    let sources = [
        format!("onvif://admin:{SECRET}@camera.example:8000"),
        format!("onvif://admin:{SECRET}@10.0.0.9"),
        // A password that holds what looks like an escape once decoded (`p%41s:/@`).
        "onvif://admin:p%2541s%3A%2F%40@10.0.0.9".to_owned(),
        format!("onvif://admin:{SECRET}@[fe80::9]:80#host=keep"),
        format!("onvif://admin:{SECRET}@10.0.0.9#host=encoder.lan"),
        format!("onvifs://admin:{SECRET}@camera.example#host={text}"),
    ];
    let known: [Vec<std::net::IpAddr>; 3] =
        [vec![], vec!["10.0.0.9".parse().map_err(|_| "ip")?], vec!["::ffff:10.0.0.9".parse().map_err(|_| "ip")?]];
    for source in &sources {
        let Ok(spec) = SourceSpec::parse(source) else { continue };
        let Ok(target) = OnvifTarget::parse(&spec) else { continue };
        for device_addrs in &known {
            for answered in [
                text.to_owned(),
                format!("rtsp://{text}"),
                format!("rtsps://{text}/live"),
                format!("http://admin@{text}"),
            ] {
                let answer = Resolved {
                    uri: answered,
                    device_addrs: device_addrs.clone(),
                    backchannel: true,
                    ..Resolved::default()
                };
                check_finished(&target, &answer)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "fuzzing_tests.rs"]
mod tests;
