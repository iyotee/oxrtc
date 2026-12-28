//! The spellings of a `hass:` source.
//!
//! ```text
//! hass:camera.front_door                    an entity of the configured instance (hass.url)
//! hass:Front door                           a camera by its name (live listing, or the files)
//! hass://host[:port]?entity_id=camera.x&token=...     go2rtc's remote spelling
//! hass://supervisor?entity_id=camera.x                 go2rtc's add-on spelling
//! ... #tls #insecure #mode=webrtc|hls|mjpeg|snapshot|auto #timeout=N #interval=MS #live #static
//! ```
//!
//! Every refusal names what is wrong and never quotes the token. Options this
//! parser does not know are left alone: the resolved source takes them.

use std::time::Duration;

use oxrtc_core::spec::timeout_secs;
use oxrtc_core::{Secret, SourceSpec, SpecError};

/// The default port of a `hass://` host with none, as go2rtc reads it: the
/// scheme's own (80, or 443 with `#tls`).
const PLAIN_PORT: u16 = 80;
const TLS_PORT: u16 = 443;
/// The longest camera name or entity id taken.
pub const MAX_NAME_CHARS: usize = 128;
/// `#interval=MS`: the shortest and the longest.
pub const INTERVAL_MS: std::ops::RangeInclusive<u64> = 100..=60_000;

/// How the picture is fetched (`#mode=`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// WebRTC when the camera offers it, else HLS, else MJPEG, else snapshots.
    #[default]
    Auto,
    /// Home Assistant's WebRTC offer/answer.
    Webrtc,
    /// The HLS stream of the camera integration.
    Hls,
    /// The MJPEG stream (`/api/camera_proxy_stream`).
    Mjpeg,
    /// Still pictures (`/api/camera_proxy`), polled.
    Snapshot,
}

impl Mode {
    /// Its name in a fragment (`#mode=hls`).
    pub fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Webrtc => "webrtc",
            Self::Hls => "hls",
            Self::Mjpeg => "mjpeg",
            Self::Snapshot => "snapshot",
        }
    }
}

/// Which side of the resolver to use (`#live`, `#static`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Force {
    /// Only the live API.
    Live,
    /// Only Home Assistant's files.
    Static,
}

/// What the source names.
#[derive(Clone, PartialEq, Eq)]
pub enum Target {
    /// `hass:<name or entity id>`, on the configured instance.
    Named(String),
    /// `hass://host[:port]?entity_id=...&token=...`.
    Remote {
        /// The host, without brackets.
        host: String,
        /// The port (the scheme's own when the spec has none).
        port: u16,
        /// The camera entity.
        entity_id: String,
        /// The long-lived token the spec carries, if any.
        token: Option<Secret>,
    },
    /// `hass://supervisor?entity_id=...`: the add-on's Supervisor proxy.
    Supervisor {
        /// The camera entity.
        entity_id: String,
    },
}

impl std::fmt::Debug for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Named(name) => f.debug_tuple("Named").field(name).finish(),
            Self::Remote { host, port, entity_id, token } => f
                .debug_struct("Remote")
                .field("host", host)
                .field("port", port)
                .field("entity_id", entity_id)
                .field("token", &token.as_ref().map(|_| "***"))
                .finish(),
            Self::Supervisor { entity_id } => f.debug_struct("Supervisor").field("entity_id", entity_id).finish(),
        }
    }
}

/// A parsed `hass:` source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HassSpec {
    /// What it names.
    pub target: Target,
    /// `#mode=`.
    pub mode: Mode,
    /// `#tls`: `wss://` and `https://` to the host.
    pub tls: bool,
    /// `#insecure`: do not check the certificate.
    pub insecure: bool,
    /// `#timeout=N`.
    pub timeout: Option<Duration>,
    /// `#interval=MS`: the pause between snapshots.
    pub interval: Option<Duration>,
    /// `#live` or `#static`.
    pub force: Option<Force>,
}

fn invalid(why: impl Into<String>) -> SpecError {
    SpecError::Invalid(why.into())
}

/// Whether `id` is a camera entity id: `camera.` and a lower-case object id.
pub fn is_camera_entity(id: &str) -> bool {
    id.strip_prefix("camera.").is_some_and(|object| {
        !object.is_empty()
            && object.len() <= MAX_NAME_CHARS
            && object.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            && !object.starts_with('_')
            && !object.ends_with('_')
    })
}

impl HassSpec {
    /// Reads a `hass:` source.
    pub fn parse(spec: &SourceSpec) -> Result<Self, SpecError> {
        if spec.scheme() != "hass" {
            return Err(invalid("not a hass: source"));
        }
        let mode = match spec.fragment("mode") {
            None | Some("auto") => Mode::Auto,
            Some("webrtc") => Mode::Webrtc,
            Some("hls") => Mode::Hls,
            Some("mjpeg") => Mode::Mjpeg,
            Some("snapshot") => Mode::Snapshot,
            Some(_) => return Err(invalid("#mode must be auto, webrtc, hls, mjpeg or snapshot")),
        };
        let timeout = match spec.fragment("timeout") {
            None => None,
            Some(raw) => Some(Duration::from_secs(
                timeout_secs(raw).ok_or_else(|| invalid("#timeout must be a number of seconds from 1 to 3600"))?,
            )),
        };
        let interval = match spec.fragment("interval") {
            None => None,
            Some(raw) => match raw.parse::<u64>() {
                Ok(ms) if INTERVAL_MS.contains(&ms) => Some(Duration::from_millis(ms)),
                _ => return Err(invalid("#interval must be a number of milliseconds from 100 to 60000")),
            },
        };
        let force = match (spec.flag("live"), spec.flag("static")) {
            (true, true) => return Err(invalid("#live and #static exclude each other")),
            (true, false) => Some(Force::Live),
            (false, true) => Some(Force::Static),
            (false, false) => None,
        };
        let tls = spec.flag("tls");
        let insecure = spec.flag("insecure");
        let target = parse_target(spec.target(), tls)?;
        Ok(Self { target, mode, tls, insecure, timeout, interval, force })
    }
}

fn parse_target(target: &str, tls: bool) -> Result<Target, SpecError> {
    let Some(rest) = target.strip_prefix("//") else {
        return parse_named(target);
    };
    let (authority, query) = rest.split_once('?').unwrap_or((rest, ""));
    let authority = authority.trim_end_matches('/');
    if authority.contains('@') {
        return Err(invalid("hass:// takes the token as ?token=..., not as user information"));
    }
    let mut entity = None;
    let mut token = None;
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        match key {
            "entity_id" => entity = Some(percent_decode(value)?),
            "token" => token = Some(percent_decode(value)?),
            _ => {}
        }
    }
    let entity_id =
        entity.filter(|e| !e.is_empty()).ok_or_else(|| invalid("hass:// needs ?entity_id=camera.<name>"))?;
    if !is_camera_entity(&entity_id) {
        return Err(invalid("entity_id must be a camera entity (camera.<name>)"));
    }
    let (host, port) = split_host(authority, if tls { TLS_PORT } else { PLAIN_PORT })?;
    if host.eq_ignore_ascii_case("supervisor") {
        if token.is_some() {
            return Err(invalid("hass://supervisor takes no token: the add-on's own is used"));
        }
        return Ok(Target::Supervisor { entity_id });
    }
    let token = match token {
        None => None,
        Some(t) if t.is_empty() => return Err(invalid("the token is empty")),
        Some(t) => Some(Secret::new(t)),
    };
    Ok(Target::Remote { host, port, entity_id, token })
}

fn parse_named(name: &str) -> Result<Target, SpecError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(invalid("hass: needs a camera name or entity id (hass:camera.front_door)"));
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(invalid("the camera name is too long"));
    }
    if name.starts_with("camera.") {
        return if is_camera_entity(name) {
            Ok(Target::Named(name.to_owned()))
        } else {
            Err(invalid("not a valid camera entity id"))
        };
    }
    if name.contains(['/', '?', '\\']) {
        return Err(invalid("a camera name cannot contain / ? or \\"));
    }
    Ok(Target::Named(name.to_owned()))
}

fn split_host(authority: &str, default: u16) -> Result<(String, u16), SpecError> {
    let bad = || invalid("the host or port is invalid");
    if authority.is_empty() {
        return Err(invalid("hass:// needs a host (hass://ha.local:8123?entity_id=...)"));
    }
    let (host, port) = if let Some(inner) = authority.strip_prefix('[') {
        let (host, tail) = inner.split_once(']').ok_or_else(bad)?;
        let port = match tail {
            "" => default,
            _ => tail.strip_prefix(':').and_then(|p| p.parse().ok()).ok_or_else(bad)?,
        };
        (host, port)
    } else {
        match authority.rsplit_once(':') {
            Some((h, p)) => (h, p.parse().map_err(|_| bad())?),
            None => (authority, default),
        }
    };
    let name_ok = host.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b':'));
    if host.is_empty() || port == 0 || !name_ok {
        return Err(bad());
    }
    Ok((host.to_owned(), port))
}

/// Decodes `%XX` and `+`-free query text; refuses a bad escape or non-UTF-8.
fn percent_decode(text: &str) -> Result<String, SpecError> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        if b == b'%' {
            let hex = bytes.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok());
            let byte = hex
                .and_then(|h| u8::from_str_radix(h, 16).ok())
                .ok_or_else(|| invalid("a bad %-escape in the query"))?;
            out.push(byte);
            i += 3;
        } else {
            out.push(b);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| invalid("the query is not UTF-8"))
}

#[cfg(test)]
#[path = "spec_tests.rs"]
mod tests;
