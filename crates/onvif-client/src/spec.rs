//! The `onvif://` source text (`OVB2`).
//!
//! `onvif://[user:pass@]host[:port][/device_path][?subtype=<token or index>][&snapshot]`
//! is go2rtc's spelling (its README: `onvif://admin:password@192.168.1.123`,
//! `:8000` for Reolink, `:2020` for Tapo, `subtype=MediaProfile00000`,
//! `subtype=0`, `&snapshot`), so a file written for go2rtc runs. On top of it
//! oxrtc has `onvifs://` (the device service over TLS), and the options
//! `#profile=`, `#resolve=`, `#timeout=N`, `#verify` and `#insecure`.
//!
//! Where it differs from go2rtc, and why:
//!
//! - the path of the address is the device service's path, `/onvif/device_service`
//!   when none is written; go2rtc's `NewClient` replaces any path with that one;
//! - a `subtype` that is not a number is a token, as go2rtc reads it; one that
//!   is a number is an index into the camera's profiles in its own order, an
//!   empty one is index 0, as go2rtc reads them;
//! - `&snapshot=0` and `&snapshot=false` are off (go2rtc takes the bare word
//!   and any value alike).
//!
//! The text holds a password: the [`Debug`](std::fmt::Debug) form of an
//! [`OnvifTarget`] never shows it.

use std::fmt;
use std::time::Duration;

use oxrtc_core::{SourceSpec, SpecError};
use percent_encoding::percent_decode_str;
use url::Url;

use crate::httpauth::Credentials;

/// The path of the device service when the address names none.
pub const DEFAULT_PATH: &str = "/onvif/device_service";

/// The longest profile token accepted, in bytes (ONVIF tokens are short
/// names; this one is a bound on what a source text can make a SOAP body hold).
pub const MAX_TOKEN_LEN: usize = 256;

/// The most digits an index may have; a longer run of digits is a token.
const MAX_INDEX_DIGITS: usize = 6;

/// Which profile of the camera is the source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selector {
    /// None named: the camera's first profile, as go2rtc does.
    First,
    /// The n-th profile in the camera's own order (`subtype=2`).
    Index(usize),
    /// The profile with this token (`subtype=MediaProfile00001`).
    Token(String),
    /// A choice by what the profiles are (`#profile=sub`): the meaning is
    /// the resolver's (`OVB3`).
    Kind(ProfileKind),
}

/// The choices of `#profile=` that name a kind of profile, not one profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileKind {
    /// The highest resolution that is H.264 or MJPEG, ties by bitrate.
    Main,
    /// The lowest resolution that is still a video.
    Sub,
    /// The highest resolution, H.265 allowed.
    Best,
    /// The lowest resolution.
    Lowest,
    /// The highest resolution among the H.264 profiles.
    H264,
    /// The highest resolution among the H.265 profiles.
    H265,
    /// The highest resolution among the Motion JPEG profiles.
    Mjpeg,
}

/// Which host the stream address a camera answers is played from (`#host=`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum HostPolicy {
    /// The device's own host, whatever the camera answered, unless the
    /// answer names an address the device's name resolves to: the default,
    /// the one that keeps a hostile camera from aiming oxrtc at the LAN.
    #[default]
    Device,
    /// `#host=keep`: the host the camera answered, for a camera that streams
    /// from a separate encoder box. The user's credential goes there too.
    Keep,
    /// `#host=<name>`: always this host, with the port and path the camera answered.
    Named(String),
}

/// Whether the camera is asked again at each connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolveMode {
    /// At each connection: the camera may have moved its stream, or changed
    /// its tokens (go2rtc does this: `streamOnvif` runs at each connection).
    Connect,
    /// Once, and the first answer is kept for every later connection.
    Once,
}

/// A parsed `onvif://` or `onvifs://` source.
#[derive(Clone)]
pub struct OnvifTarget {
    device: Url,
    credentials: Option<Credentials>,
    /// Which profile is wanted.
    pub selector: Selector,
    /// Whether the JPEG still is wanted rather than the stream (`&snapshot`).
    pub snapshot: bool,
    /// When the camera is asked.
    pub resolve: ResolveMode,
    /// `#verify`: the device's certificate is checked (`onvifs://` only).
    pub verify: bool,
    /// `#insecure`: no check of any certificate, the device's or the stream's.
    pub insecure: bool,
    /// `#timeout=N`, when written.
    pub timeout: Option<Duration>,
    /// `#host=`: which host the answered stream address is played from.
    pub host: HostPolicy,
    /// `#profiles=all`: one source per profile of the camera, made when the
    /// stream is added ([`crate::choose::expand`]); never a driver's own.
    pub all_profiles: bool,
    forward: Vec<(String, String)>,
}

impl fmt::Debug for OnvifTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OnvifTarget")
            .field(
                "device",
                &format_args!("{}://{}{}", self.device.scheme(), host_port(&self.device), self.device.path()),
            )
            .field("credentials", &self.credentials.as_ref().map(|_| "***"))
            .field("selector", &self.selector)
            .field("snapshot", &self.snapshot)
            .field("resolve", &self.resolve)
            .field("verify", &self.verify)
            .field("insecure", &self.insecure)
            .field("timeout", &self.timeout)
            .field("host", &self.host)
            .field("all_profiles", &self.all_profiles)
            .field("forward", &self.forward.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>())
            .finish()
    }
}

fn invalid(message: impl Into<String>) -> SpecError {
    SpecError::Invalid(message.into())
}

fn host_port(url: &Url) -> String {
    let host = url.host_str().unwrap_or_default();
    url.port().map_or_else(|| host.to_owned(), |port| format!("{host}:{port}"))
}

fn decode(part: &str, what: &str) -> Result<String, SpecError> {
    percent_decode_str(part)
        .decode_utf8()
        .map(std::borrow::Cow::into_owned)
        .map_err(|_| invalid(format!("the {what} of the source is not valid UTF-8 once decoded")))
}

fn selector_of(text: &str) -> Result<Selector, SpecError> {
    if text.is_empty() {
        return Ok(Selector::Index(0));
    }
    if text.len() > MAX_TOKEN_LEN {
        return Err(invalid(format!("a profile token longer than {MAX_TOKEN_LEN} bytes")));
    }
    if text.len() <= MAX_INDEX_DIGITS && text.bytes().all(|b| b.is_ascii_digit()) {
        return text.parse().map(Selector::Index).map_err(|_| invalid("a profile index that is not a number"));
    }
    Ok(Selector::Token(text.to_owned()))
}

fn profile_of(text: &str) -> Result<Selector, SpecError> {
    Ok(match text {
        "main" => Selector::Kind(ProfileKind::Main),
        "sub" => Selector::Kind(ProfileKind::Sub),
        "best" => Selector::Kind(ProfileKind::Best),
        "lowest" => Selector::Kind(ProfileKind::Lowest),
        "h264" => Selector::Kind(ProfileKind::H264),
        "h265" => Selector::Kind(ProfileKind::H265),
        "mjpeg" | "jpeg" => Selector::Kind(ProfileKind::Mjpeg),
        "" => return Err(invalid("#profile needs a value: main, sub, best, lowest, an index or a token")),
        other => selector_of(other)?,
    })
}

/// `#token=`: a token whatever it looks like (a camera whose tokens are `1`
/// and `2` is not asking for the profiles at those indexes), percent-decoded.
fn token_of(text: &str) -> Result<Selector, SpecError> {
    let token = decode(text, "profile token")?;
    if token.is_empty() || token.len() > MAX_TOKEN_LEN {
        return Err(invalid(format!("#token needs a profile token of 1 to {MAX_TOKEN_LEN} bytes")));
    }
    Ok(Selector::Token(token))
}

/// `#host=<name>`: a host name or address, checked as the URL crate does.
fn host_of(text: &str) -> Result<String, SpecError> {
    url::Host::parse(text).map(|host| host.to_string()).map_err(|_| invalid("#host is not a host name or address"))
}

/// The value of `key` in the query, percent-decoded; the last one wins.
fn query_value(url: &Url, key: &str) -> Option<String> {
    url.query_pairs().filter(|(k, _)| k == key).map(|(_, v)| v.into_owned()).last()
}

impl OnvifTarget {
    /// Reads an `onvif://` or `onvifs://` source.
    ///
    /// # Errors
    /// [`SpecError::Invalid`] naming what is wrong, never quoting the text.
    pub fn parse(spec: &SourceSpec) -> Result<Self, SpecError> {
        let tls = match spec.scheme() {
            "onvif" => false,
            "onvifs" => true,
            other => return Err(invalid(format!("scheme {other:?} is not ONVIF"))),
        };
        // The url crate's messages never quote the input, so they cannot leak a password.
        let (_, rest) = spec.base().split_once(':').ok_or_else(|| invalid("no address"))?;
        let mut device = Url::parse(&format!("{}:{rest}", if tls { "https" } else { "http" }))
            .map_err(|e| invalid(format!("not a URL: {e}")))?;
        if device.host_str().is_none_or(str::is_empty) {
            return Err(invalid("the URL has no host"));
        }
        let credentials = if device.username().is_empty() && device.password().is_none() {
            None
        } else {
            let user = decode(device.username(), "user name")?;
            let password = decode(device.password().unwrap_or_default(), "password")?;
            Some(Credentials::new(user, password))
        };
        let snapshot = query_value(&device, "snapshot").is_some_and(|v| !matches!(v.as_str(), "0" | "false"));
        let subtype = query_value(&device, "subtype");
        // Neither belongs to the address the device is called on.
        let _ = device.set_username("");
        let _ = device.set_password(None);
        device.set_query(None);
        device.set_fragment(None);
        if device.path().is_empty() || device.path() == "/" {
            device.set_path(DEFAULT_PATH);
        }

        let profile = spec.fragment("profile").map(profile_of).transpose()?;
        let token = spec.fragment("token").map(token_of).transpose()?;
        let all_profiles = match spec.fragment("profiles") {
            None => false,
            Some("all") => true,
            Some(_) => return Err(invalid("#profiles is all")),
        };
        let selector = match (subtype, profile, token) {
            (None, None, None) => Selector::First,
            (Some(text), None, None) => selector_of(&text)?,
            (None, Some(selector), None) | (None, None, Some(selector)) => selector,
            _ => {
                return Err(invalid(
                    "?subtype=, #profile= and #token= each choose the profile, and the source writes both of them: write one",
                ));
            }
        };
        if all_profiles && selector != Selector::First {
            return Err(invalid("#profiles=all takes every profile: it cannot also choose one"));
        }
        let host = match spec.fragment("host") {
            None => HostPolicy::Device,
            Some("keep") => HostPolicy::Keep,
            Some("") => return Err(invalid("#host needs keep or a host name")),
            Some(name) => HostPolicy::Named(host_of(name)?),
        };
        let resolve = match spec.fragment("resolve") {
            None | Some("connect") => ResolveMode::Connect,
            Some("once") => ResolveMode::Once,
            Some(_) => return Err(invalid("#resolve is connect or once")),
        };
        let (verify, insecure) = (spec.flag("verify"), spec.flag("insecure"));
        if verify && insecure {
            return Err(invalid("#verify and #insecure contradict each other"));
        }
        if verify && !tls {
            return Err(invalid("#verify is for onvifs:// sources"));
        }
        let timeout = spec.fragment("timeout").map(|_| spec.timeout(Duration::ZERO)).transpose()?;
        // What go2rtc appends to the resolved address, minus what is read here.
        let forward = spec
            .fragments()
            .filter(|(key, _)| !matches!(*key, "profile" | "profiles" | "token" | "host" | "resolve"))
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect();
        Ok(Self {
            device,
            credentials,
            selector,
            snapshot,
            resolve,
            verify,
            insecure,
            timeout,
            host,
            all_profiles,
            forward,
        })
    }

    /// The device service's address, without credentials, query or fragment.
    #[must_use]
    pub fn device_url(&self) -> &Url {
        &self.device
    }

    /// The user and password the source was written with.
    #[must_use]
    pub fn credentials(&self) -> Option<&Credentials> {
        self.credentials.as_ref()
    }

    /// The fragments to pass on to the source this one resolves to, as
    /// written (`#timeout`, `#backchannel`, `#media`...): `#verify` and
    /// `#insecure` are included, and [`crate::uri`] keeps each only where the
    /// resolved scheme reads it.
    #[must_use]
    pub fn forwarded(&self) -> &[(String, String)] {
        &self.forward
    }
}

#[cfg(test)]
#[path = "spec_tests.rs"]
mod tests;
