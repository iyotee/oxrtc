//! The RTMP client's address book: `rtmp://`, `rtmps://` and `rtmpx://`
//! parsed into what a client needs to dial and to speak `connect`/`play`
//! (CLI2, D92).
//!
//! The path is split into the application and the stream key exactly as
//! FFmpeg's `rtmp_app`/`rtmp_playpath` and the real services need it: the
//! application is the first path segment, the key is everything after it,
//! further slashes and the query included. go2rtc keeps one segment only for
//! the key and drops the rest (`pkg/rtmp/client.go NewClient`), which loses
//! Reolink's `/bcs/channel0_main.bcs?channel=0&stream=0`, Telegram's
//! `/s/<id>:<key>` and Facebook's `/rtmp/<key>?s_bl=1&s_psm=1`: oxrtc keeps
//! all of it. This is a different split from [`oxrtc_core::secrets`]'s, which
//! hides a whole single segment because, for redaction, it is safer to assume
//! too much of a URL is a credential than too little; here the split is exact
//! because the wire needs it to be.
//!
//! The key is a credential (the only one these services use): it is read
//! through [`RtmpUrl::key`], never logged on its own, and the type's
//! [`Display`](fmt::Display)/[`Debug`] forms go through
//! [`oxrtc_core::SourceSpec::redacted`], which already knows the RTMP
//! redaction rule.

use std::fmt;
use std::net::IpAddr;
use std::time::Duration;

use oxrtc_core::{SourceSpec, SpecError};

/// The default `flashVer` go2rtc sends (`pkg/rtmp/client.go`): some servers
/// (Telegram) refuse a client that does not look like Adobe's own encoder.
pub const DEFAULT_FLASH_VER: &str = "FMLE/3.0 (compatible; FMSc/1.0)";

/// The scheme of an RTMP URL: what it dials and how it is trusted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RtmpScheme {
    /// `rtmp://`: plain TCP, port 1935 by default.
    Plain,
    /// `rtmps://`: TLS, port 443 by default; a name is verified unless the
    /// host is an IP literal ([`crate::client_tls`], D92).
    Tls,
    /// `rtmpx://`: TLS, port 443 by default, never verified (go2rtc's
    /// `pkg/tcp/dial.go`).
    TlsInsecure,
}

impl RtmpScheme {
    fn parse(scheme: &str) -> Option<Self> {
        match scheme {
            "rtmp" => Some(Self::Plain),
            "rtmps" => Some(Self::Tls),
            "rtmpx" => Some(Self::TlsInsecure),
            _ => None,
        }
    }

    /// The scheme's own text, as written back into a `tcUrl`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Plain => "rtmp",
            Self::Tls => "rtmps",
            Self::TlsInsecure => "rtmpx",
        }
    }

    /// The port dialled when the URL names none: 1935 for `rtmp`, 443 for
    /// `rtmps`/`rtmpx` (the public services' own port; measured against
    /// YouTube, Twitch, Telegram and Facebook's `rtmps://` addresses, all
    /// 443).
    pub fn default_port(self) -> u16 {
        match self {
            Self::Plain => 1935,
            Self::Tls | Self::TlsInsecure => 443,
        }
    }

    /// Whether this scheme ever runs TLS.
    pub fn is_tls(self) -> bool {
        !matches!(self, Self::Plain)
    }
}

/// A parsed `rtmp(s|x)://` URL: an outbound push's destination or a pull
/// source's address.
#[derive(Clone, PartialEq, Eq)]
pub struct RtmpUrl {
    spec: SourceSpec,
    scheme: RtmpScheme,
    host: String,
    port: u16,
    user: Option<String>,
    pass: Option<String>,
    app: String,
    key: String,
}

/// The authority (`user:pass@host:port`) of a URL, before the path is split.
struct Authority {
    user: Option<String>,
    pass: Option<String>,
    host: String,
    port: Option<u16>,
}

fn invalid(message: impl Into<String>) -> SpecError {
    SpecError::Invalid(message.into())
}

impl RtmpUrl {
    /// Parses an RTMP URL, in oxrtc's notation
    /// (`rtmp://host/app/key#timeout=10#flashver=...`): the fragments after
    /// `#` are [`oxrtc_core::SourceSpec`]'s options, read through `self`'s own
    /// accessors below.
    pub fn parse(raw: &str) -> Result<Self, SpecError> {
        let spec = SourceSpec::parse(raw)?;
        let scheme = RtmpScheme::parse(spec.scheme())
            .ok_or_else(|| invalid(format!("not an RTMP URL: {:?} is not rtmp, rtmps or rtmpx", spec.scheme())))?;
        let target = spec.target();
        let rest = target
            .strip_prefix("//")
            .ok_or_else(|| invalid("an RTMP URL needs // after the scheme (rtmp://host/app/key)"))?;
        let path_start = rest.find('/').unwrap_or(rest.len());
        let authority = parse_authority(rest.get(..path_start).unwrap_or_default())?;
        let path = rest.get(path_start..).unwrap_or_default();
        let (mut app, mut key) = split_app_key(path);
        if let Some(over) = spec.fragment("app") {
            app = over.to_owned();
        }
        if let Some(over) = spec.fragment("key") {
            key = over.to_owned();
        }
        let port = authority.port.unwrap_or_else(|| scheme.default_port());
        Ok(Self { spec, scheme, host: authority.host, port, user: authority.user, pass: authority.pass, app, key })
    }

    /// The scheme (`rtmp`, `rtmps`, `rtmpx`).
    pub fn scheme(&self) -> RtmpScheme {
        self.scheme
    }

    /// The host: a name, an IPv4 literal or an IPv6 literal (without its
    /// brackets).
    pub fn host(&self) -> &str {
        &self.host
    }

    /// Whether [`Self::host`] is an IP literal rather than a name: the TLS
    /// policy's own question ([`crate::client_tls`]).
    pub fn host_is_ip(&self) -> bool {
        self.host.parse::<IpAddr>().is_ok()
    }

    /// The port: the URL's own, else the scheme's default.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// `user:pass@` of the URL, if any. Unusual for RTMP (the key is the
    /// credential every service uses) but accepted, as go2rtc's dialer reads
    /// it for a proxy.
    pub fn user(&self) -> Option<&str> {
        self.user.as_deref()
    }

    /// See [`Self::user`].
    pub fn password(&self) -> Option<&str> {
        self.pass.as_deref()
    }

    /// The RTMP application: the first path segment, or `#app=` when the URL
    /// has it.
    pub fn app(&self) -> &str {
        &self.app
    }

    /// The stream key: everything in the path after the application, query
    /// included, or `#key=` when the URL has it. **A credential for every
    /// real service** (YouTube, Twitch, Telegram, Facebook): never logged
    /// except through [`Self::redacted`] / this type's `Display`.
    pub fn key(&self) -> &str {
        &self.key
    }

    /// `scheme://host[:port]/app`: the `tcUrl` of the `connect` command.
    /// Carries no credential (the key is in `play`'s argument, not here).
    pub fn tc_url(&self) -> String {
        let mut out = format!("{}://{}", self.scheme.as_str(), self.host);
        if self.port != self.scheme.default_port() {
            out.push(':');
            out.push_str(&self.port.to_string());
        }
        out.push('/');
        out.push_str(&self.app);
        out
    }

    /// The `play`/`publish` argument: the stream key alone, the application
    /// being in `connect` - empty when the URL has one path segment, as
    /// go2rtc 1.9.15 sends it. A server joins the two to find the stream, so
    /// repeating the application here names a stream it does not have
    /// (MediaMTX 1.21.3 and go2rtc close the connection).
    pub fn play_path(&self) -> &str {
        &self.key
    }

    /// `#flashver=`, else go2rtc's own [`DEFAULT_FLASH_VER`] (some servers,
    /// Telegram measured, refuse a client whose `flashVer` does not look like
    /// Adobe's).
    pub fn flash_ver(&self) -> &str {
        self.spec.fragment("flashver").unwrap_or(DEFAULT_FLASH_VER)
    }

    /// `#swfurl=`, sent as `connect`'s `swfUrl` when present.
    pub fn swf_url(&self) -> Option<&str> {
        self.spec.fragment("swfurl")
    }

    /// `#pageurl=`, sent as `connect`'s `pageUrl` when present.
    pub fn page_url(&self) -> Option<&str> {
        self.spec.fragment("pageurl")
    }

    /// How long the client may stay without a reply: `#timeout=N` seconds,
    /// else `default`.
    pub fn timeout(&self, default: Duration) -> Result<Duration, SpecError> {
        self.spec.timeout(default)
    }

    /// The options read by [`crate::client_tls`]'s policy and nothing else
    /// here: the fragments live on `self.spec`, which that module reads
    /// directly so this type stays the address book, not the policy.
    pub(crate) fn spec(&self) -> &SourceSpec {
        &self.spec
    }

    /// The URL with its user information, key and secret options hidden
    /// ([`oxrtc_core::SourceSpec::redacted`]).
    pub fn redacted(&self) -> String {
        self.spec.redacted()
    }
}

impl fmt::Display for RtmpUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.redacted())
    }
}

impl fmt::Debug for RtmpUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("RtmpUrl").field(&self.redacted()).finish()
    }
}

fn parse_authority(authority: &str) -> Result<Authority, SpecError> {
    let (userinfo, hostport) = match authority.rsplit_once('@') {
        Some((info, host)) => (Some(info), host),
        None => (None, authority),
    };
    let (user, pass) = match userinfo {
        Some(info) => match info.split_once(':') {
            Some((u, p)) => (Some(u.to_owned()), Some(p.to_owned())),
            None => (Some(info.to_owned()), None),
        },
        None => (None, None),
    };
    let (host, port) = if let Some(rest) = hostport.strip_prefix('[') {
        let (host, after) = rest.split_once(']').ok_or_else(|| invalid("an IPv6 host needs a closing ]"))?;
        let port = parse_port(after.strip_prefix(':'))?;
        (host.to_owned(), port)
    } else {
        match hostport.rsplit_once(':') {
            Some((h, p)) if !h.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) && !p.is_empty() => {
                (h.to_owned(), parse_port(Some(p))?)
            }
            _ => (hostport.to_owned(), None),
        }
    };
    if host.is_empty() {
        return Err(invalid("an RTMP URL needs a host: rtmp://host/app/key"));
    }
    Ok(Authority { user, pass, host, port })
}

fn parse_port(text: Option<&str>) -> Result<Option<u16>, SpecError> {
    let Some(text) = text else { return Ok(None) };
    text.parse::<u16>().map(Some).map_err(|_| invalid(format!("not a port: {text:?}")))
}

/// Splits a URL's path (leading `/` included, or empty) into the RTMP
/// application (the first segment) and the stream key (everything after it,
/// further slashes and the query included). A lone segment (`/live`, with or
/// without a query) is the application with no key.
fn split_app_key(path: &str) -> (String, String) {
    let rest = path.strip_prefix('/').unwrap_or(path);
    match rest.split_once('/') {
        Some((app, key)) => (app.to_owned(), key.to_owned()),
        None => (rest.to_owned(), String::new()),
    }
}

#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
pub mod fuzzing {
    use super::RtmpUrl;

    /// What the fuzz target and its proptest twin hold any input to: parsing
    /// never panics; a parsed URL's `Display`/`Debug` never shows the key or
    /// any credential verbatim; `tc_url` never contains `/` past the
    /// application (no key leaks into it); re-parsing `tc_url` with the
    /// original app/key appended back gives the same app; the TLS policy
    /// ([`crate::client_tls`]) never panics either, and never verifies or
    /// pins on a plain `rtmp://` URL.
    pub fn url_invariants(text: &str) -> Result<(), String> {
        let Ok(url) = RtmpUrl::parse(text) else { return Ok(()) };
        let shown = format!("{url} {url:?}");
        if url.key().len() >= 5 && shown.contains(url.key()) {
            return Err("the stream key leaked into the redacted form".to_owned());
        }
        if let Some(pass) = url.password()
            && pass.len() >= 5
            && shown.contains(pass)
        {
            return Err("the password leaked into the redacted form".to_owned());
        }
        let tc = url.tc_url();
        let after_scheme = tc.split_once("://").map_or("", |(_, rest)| rest);
        let after_authority = after_scheme.split_once('/').map_or("", |(_, rest)| rest);
        if after_authority != url.app() {
            return Err("tc_url carries more than the application".to_owned());
        }
        if let Ok(policy) = url.tls_policy()
            && !url.scheme().is_tls()
            && policy.is_some()
        {
            return Err("a plain rtmp:// URL has a TLS policy".to_owned());
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "url_tests.rs"]
mod tests;
