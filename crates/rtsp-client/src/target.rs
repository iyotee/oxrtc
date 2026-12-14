//! What an `rtsp://` source points at, decided without any I/O: our own relay
//! (a loopback URL on one of our ports) or a camera.

use std::borrow::Cow;
use std::fmt;
use std::net::IpAddr;
use std::time::Duration;

use oxrtc_core::{Fingerprint, MediaFilter, SourceSpec, SpecError};
use percent_encoding::percent_decode_str;
use retina::client::Credentials;
use url::Url;

use crate::options::{self, ClientTransport, Transport, UdpSettings};

/// Port used when an `rtsp://` URL names none (RFC 2326).
pub const DEFAULT_RTSP_PORT: u16 = 554;

/// Port used when an `rtsps://` URL names none (IANA's `rtsps`, which is also
/// the one openIVR's TLS policy probes).
pub const DEFAULT_RTSPS_PORT: u16 = 322;

/// What a source that names nothing gets: the file's `rtsp.client` keys and
/// the factory's stall timeout.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Defaults {
    pub(crate) stall_timeout: Duration,
    pub(crate) transport: ClientTransport,
    pub(crate) udp: UdpSettings,
    pub(crate) bind: Option<IpAddr>,
}

/// Where a source points.
pub(crate) enum Target {
    /// A stream of this server: read in-process.
    Loopback {
        /// The stream name (the URL path without its leading `/`).
        name: String,
        /// The go2rtc query (`video`, `audio=opus`...), possibly empty.
        query: String,
    },
    /// A camera.
    Camera(Box<CameraTarget>),
}

/// A camera to connect to.
pub(crate) struct CameraTarget {
    /// The URL handed to retina, user information removed.
    pub(crate) url: Url,
    /// The user information of the source, percent-decoded.
    pub(crate) creds: Option<Credentials>,
    /// No frame for this long ends the run with `Stalled`.
    pub(crate) stall_timeout: Duration,
    /// `rtsps://` and `rtspx://`: RTSP over TLS.
    pub(crate) tls: bool,
    /// `#verify`: an `rtsps` camera's certificate is checked (D20).
    pub(crate) verify: bool,
    /// The port a TLS URL that names none dials: 322 for `rtsps` (D20), 554
    /// for `rtspx`, as go2rtc's.
    pub(crate) tls_port: u16,
    /// The scheme the source was written with (a warning names it).
    pub(crate) scheme: &'static str,
    /// How the media reaches us (`#transport`, else the file's default).
    pub(crate) transport: Transport,
    /// `#fingerprint=`: the one certificate an `rtsps` camera may present
    /// (D67), in place of any check of the chain.
    pub(crate) pin: Option<Fingerprint>,
    /// `#media=`: the media of the camera this source takes (D67).
    pub(crate) media: MediaFilter,
    /// How a UDP read binds its ports and holds its packets (the file's `rtsp.client`).
    pub(crate) udp: UdpSettings,
    /// `rtsp.client.bind`: the local address of the connections.
    pub(crate) bind: Option<IpAddr>,
    /// `#any_port`: the camera's datagrams are taken from any of its ports.
    pub(crate) any_port: bool,
}

impl fmt::Debug for CameraTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The URL carries no user information any more; the credentials are
        // never printed, not even the user name.
        f.debug_struct("CameraTarget")
            .field("url", &self.url.as_str())
            .field("creds", &self.creds.as_ref().map(|_| "***"))
            .field("stall_timeout", &self.stall_timeout)
            .field("tls", &self.tls)
            .field("verify", &self.verify)
            .field("tls_port", &self.tls_port)
            .field("scheme", &self.scheme)
            .field("transport", &self.transport)
            .field("pin", &self.pin)
            .field("media", &self.media)
            .field("udp", &self.udp)
            .field("bind", &self.bind)
            .field("any_port", &self.any_port)
            .finish()
    }
}

fn invalid(reason: impl Into<String>) -> SpecError {
    SpecError::Invalid(reason.into())
}

/// Whether a URL host is this machine.
pub(crate) fn is_loopback_host(host: &str) -> bool {
    let bare = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(host);
    host.eq_ignore_ascii_case("localhost") || bare.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

fn decode(part: &str, what: &str) -> Result<String, SpecError> {
    percent_decode_str(part)
        .decode_utf8()
        .map(Cow::into_owned)
        .map_err(|_| invalid(format!("the {what} of the source is not valid UTF-8 once decoded")))
}

/// Whether the certificate of an `rtsps` camera is checked: only with
/// `#verify` (D20). `#insecure`, the flag go2rtc's and this server's `https`
/// sources use for "check nothing", is what an `rtsps` source already does, so
/// it is accepted and changes nothing; both at once say two things. A
/// `#fingerprint` names the one certificate that goes through, which no other
/// option of the three can also say. An `rtspx` source never checks the
/// certificate, as go2rtc's, so `#verify` and `#fingerprint` have no meaning there.
fn verification(spec: &SourceSpec, scheme: &str) -> Result<(bool, Option<Fingerprint>), SpecError> {
    let (verify, insecure) = (spec.flag("verify"), spec.flag("insecure"));
    if verify && insecure {
        return Err(invalid("#verify and #insecure contradict each other"));
    }
    if verify && scheme == "rtspx" {
        return Err(invalid("#verify is for rtsps:// sources: rtspx:// never checks the certificate"));
    }
    if verify && scheme != "rtsps" {
        return Err(invalid("#verify is for rtsps:// sources"));
    }
    let pin = spec.fingerprint()?;
    if pin.is_some() && scheme != "rtsps" {
        return Err(invalid("#fingerprint is for rtsps:// sources"));
    }
    if pin.is_some() && (verify || insecure) {
        return Err(invalid("#fingerprint pins the certificate: it is not written with #verify or #insecure"));
    }
    Ok((verify, pin))
}

/// Classifies `spec` (scheme `rtsp`, `rtsps` or `rtspx`).
pub(crate) fn parse(spec: &SourceSpec, loopback_ports: &[u16], defaults: Defaults) -> Result<Target, SpecError> {
    // The url crate's messages never quote the input, so they cannot leak a password.
    let mut url = Url::parse(spec.base()).map_err(|e| invalid(format!("not a URL: {e}")))?;
    let (tls, scheme, tls_port) = match url.scheme() {
        "rtsp" => (false, "rtsp", DEFAULT_RTSP_PORT),
        "rtsps" => (true, "rtsps", DEFAULT_RTSPS_PORT),
        // go2rtc's: TLS that is never verified, on 554 when no port is named.
        "rtspx" => (true, "rtspx", DEFAULT_RTSP_PORT),
        other => return Err(invalid(format!("scheme {other:?} is not RTSP"))),
    };
    let host = url.host_str().filter(|h| !h.is_empty()).ok_or_else(|| invalid("the URL has no host"))?;
    let port = url.port().unwrap_or(DEFAULT_RTSP_PORT);
    let media = spec.media_filter()?;
    if !tls && is_loopback_host(host) && loopback_ports.contains(&port) {
        let name = url.path().strip_prefix('/').unwrap_or(url.path()).to_owned();
        let mut query = url.query().unwrap_or_default().to_owned();
        // `#media=audio` of a stream of this server is the query `audio`
        // (the query says it the way the relay does, and wins).
        if media != MediaFilter::ALL {
            if !query.is_empty() {
                return Err(invalid("#media is not written beside a query (rtsp://.../name?video): the query says it"));
            }
            query = match (media.video, media.audio) {
                (true, false) => "video",
                _ => "audio",
            }
            .to_owned();
        }
        return Ok(Target::Loopback { name, query });
    }
    let stall_timeout = spec.timeout(defaults.stall_timeout)?;
    let (verify, pin) = verification(spec, scheme)?;
    let transport = options::transport(spec, defaults.transport)?;
    options::backchannel(spec)?;
    let any_port = options::any_port(spec, &transport)?;
    let creds = if url.username().is_empty() && url.password().is_none() {
        None
    } else {
        let username = decode(url.username(), "user name")?;
        // retina writes the user name as is into a Digest `Authorization`
        // header and unwraps the result: a control or non-ASCII character
        // (`%0D%0A`, `%C3%A9`) would panic the session, or inject a header.
        if !username.bytes().all(|b| matches!(b, 0x20..=0x7E)) || username.contains('"') {
            return Err(invalid("the user name of the source must be printable ASCII without '\"'"));
        }
        let password = decode(url.password().unwrap_or_default(), "password")?;
        url.set_username("").map_err(|()| invalid("cannot remove the user name from the URL"))?;
        url.set_password(None).map_err(|()| invalid("cannot remove the password from the URL"))?;
        Some(Credentials { username, password })
    };
    if scheme == "rtspx" {
        // go2rtc asks for TLS under the name rtsps once connected: the request
        // line, and a camera's own check of it, say rtsps.
        url.set_scheme("rtsps").map_err(|()| invalid("cannot name the TLS scheme in the URL"))?;
    }
    Ok(Target::Camera(Box::new(CameraTarget {
        url,
        creds,
        stall_timeout,
        tls,
        verify,
        tls_port,
        scheme,
        transport,
        pin,
        media,
        udp: defaults.udp,
        bind: defaults.bind,
        any_port,
    })))
}

#[cfg(test)]
#[path = "target_tests.rs"]
mod tests;
