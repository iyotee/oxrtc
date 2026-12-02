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

use crate::options::{self, ClientTransport, Transport};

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
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PORTS: &[u16] = &[8554, 18_123];
    const DEFAULT: Duration = Duration::from_secs(15);

    fn target(raw: &str) -> Result<Target, SpecError> {
        parse(
            &SourceSpec::parse(raw).unwrap(),
            PORTS,
            Defaults { stall_timeout: DEFAULT, transport: ClientTransport::Tcp },
        )
    }

    fn camera(raw: &str) -> CameraTarget {
        match target(raw).unwrap() {
            Target::Camera(c) => *c,
            Target::Loopback { .. } => panic!("{raw} taken for a loopback"),
        }
    }

    fn loopback(raw: &str) -> (String, String) {
        match target(raw).unwrap() {
            Target::Loopback { name, query } => (name, query),
            Target::Camera(c) => panic!("{raw} taken for a camera: {c:?}"),
        }
    }

    #[test]
    fn our_own_ports_on_loopback_hosts_are_the_relay() {
        for host in ["127.0.0.1", "localhost", "LOCALHOST", "[::1]", "127.0.0.2"] {
            let (name, query) = loopback(&format!("rtsp://{host}:8554/camera_1_src?video#timeout=20"));
            assert_eq!(name, "camera_1_src", "{host}");
            assert_eq!(query, "video", "{host}");
        }
        assert_eq!(loopback("rtsp://127.0.0.1:18123/cam?video=h264&audio=opus").1, "video=h264&audio=opus");
        assert_eq!(loopback("rtsp://127.0.0.1:8554/cam").1, "");
    }

    #[test]
    fn other_ports_hosts_and_tls_are_cameras() {
        for raw in [
            "rtsp://127.0.0.1:9554/cam",
            "rtsp://127.0.0.1/cam",
            "rtsp://192.168.1.10:8554/cam",
            "rtsp://camera.local:8554/cam",
            "rtsps://127.0.0.1:8554/cam",
        ] {
            let c = camera(raw);
            assert_eq!(c.tls, raw.starts_with("rtsps"), "{raw}");
        }
        assert_eq!(camera("rtsp://cam/live").url.port(), None);
    }

    #[test]
    fn credentials_are_decoded_and_removed_from_the_url() {
        let c = camera("rtsp://admin:p%40ss%3Aw0rd@192.168.1.100:554/live/ch00_0?x=1#timeout=15");
        let creds = c.creds.unwrap();
        assert_eq!(creds.username, "admin");
        assert_eq!(creds.password, "p@ss:w0rd");
        assert_eq!(c.url.as_str(), "rtsp://192.168.1.100:554/live/ch00_0?x=1");
        assert_eq!(c.url.username(), "");
        assert_eq!(c.url.password(), None);

        let c = camera("rtsp://admin:p@ss@cam/live");
        assert_eq!(c.creds.unwrap().password, "p@ss");
        assert_eq!(c.url.as_str(), "rtsp://cam/live");

        let c = camera("rtsp://user@cam/live");
        let creds = c.creds.unwrap();
        assert_eq!((creds.username.as_str(), creds.password.as_str()), ("user", ""));

        assert!(camera("rtsp://cam/live").creds.is_none());
    }

    #[test]
    fn debug_never_shows_credentials() {
        let c = camera("rtsp://admin:hunter2@cam/live");
        let shown = format!("{c:?}");
        assert!(!shown.contains("hunter2") && !shown.contains("admin"), "{shown}");
    }

    #[test]
    fn timeout_fragment_sets_the_stall_timeout() {
        assert_eq!(camera("rtsp://cam/live#timeout=20").stall_timeout, Duration::from_secs(20));
        assert_eq!(camera("rtsp://cam/live#raw#timeout=3").stall_timeout, Duration::from_secs(3));
        assert_eq!(camera("rtsp://cam/live").stall_timeout, DEFAULT);
        assert_eq!(camera("rtsp://cam/live#timeout=3600").stall_timeout, Duration::from_secs(3600));
        for bad in
            ["rtsp://cam/x#timeout=", "rtsp://cam/x#timeout=abc", "rtsp://cam/x#timeout=0", "rtsp://cam/x#timeout=3601"]
        {
            assert!(matches!(target(bad), Err(SpecError::Invalid(_))), "{bad}");
        }
    }

    #[test]
    fn bad_urls_are_refused() {
        for bad in ["rtsp:", "rtsp:cam", "rtsp:///live", "rtsp://", "rtsp://[zz]/x", "rtsp://cam:99999/x"] {
            assert!(matches!(target(bad), Err(SpecError::Invalid(_))), "{bad} accepted");
        }
    }

    #[test]
    fn bad_percent_encoding_in_credentials_is_refused() {
        assert!(matches!(target("rtsp://admin:%FF%FE@cam/x"), Err(SpecError::Invalid(_))));
    }

    #[test]
    fn user_names_that_cannot_be_a_header_are_refused() {
        // SourceSpec refuses raw control characters; percent-decoding must not
        // bring them back into the Digest header retina builds.
        for bad in [
            "rtsp://a%0D%0Ab:pw@cam/x",
            "rtsp://ad%00min:pw@cam/x",
            "rtsp://jos%C3%A9:pw@cam/x",
            "rtsp://a%22b:pw@cam/x",
        ] {
            assert!(matches!(target(bad), Err(SpecError::Invalid(_))), "{bad}");
        }
        // The password is never written into a header as is: anything goes.
        assert_eq!(camera("rtsp://admin:p%0A%C3%A9%22@cam/x").creds.unwrap().password, "p\n\u{e9}\"");
        assert_eq!(camera("rtsp://my%20user:pw@cam/x").creds.unwrap().username, "my user");
    }

    #[test]
    fn refusal_messages_never_quote_the_password() {
        for bad in ["rtsp://admin:hunter2@[zz]/x", "rtsp://admin:hunter2@cam:99999/x", "rtsp://a:hunter2@c/x#timeout=x"]
        {
            let Err(SpecError::Invalid(why)) = target(bad) else { panic!("{bad} accepted") };
            assert!(!why.contains("hunter2"), "{why}");
        }
    }

    #[test]
    fn only_verify_turns_the_check_of_the_certificate_on() {
        for (raw, verify) in [
            ("rtsps://cam/x", false),
            ("rtsps://cam/x#insecure", false),
            ("rtsps://cam/x#verify", true),
            ("rtsps://cam/x#verify=1#timeout=5", true),
            ("rtsps://cam/x#verify=0", false),
            ("rtsps://cam/x#verify=false", false),
        ] {
            let camera = camera(raw);
            assert_eq!((camera.tls, camera.verify), (true, verify), "{raw}");
        }
        assert!(!camera("rtsp://cam/x").verify);
        for bad in ["rtsps://cam/x#verify#insecure", "rtsp://cam/x#verify"] {
            assert!(matches!(target(bad), Err(SpecError::Invalid(_))), "{bad}");
        }
    }

    const DIGEST: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

    #[test]
    fn media_chooses_the_tracks_a_camera_source_takes() {
        assert_eq!(camera("rtsp://cam/x").media, MediaFilter::ALL);
        assert_eq!(camera("rtsp://cam/x#media=video").media, MediaFilter { video: true, audio: false });
        assert_eq!(camera("rtsps://cam/x#media=audio#verify").media, MediaFilter { video: false, audio: true });
        assert_eq!(camera("rtsp://cam/x#media=video,audio").media, MediaFilter::ALL);
        for bad in ["none", "", "videos", "video#media=audio"] {
            assert!(matches!(target(&format!("rtsp://cam/x#media={bad}")), Err(SpecError::Invalid(_))), "{bad}");
        }
    }

    #[test]
    fn media_of_a_stream_of_this_server_is_its_query() {
        assert_eq!(loopback("rtsp://127.0.0.1:8554/cam#media=audio"), ("cam".into(), "audio".into()));
        assert_eq!(loopback("rtsp://127.0.0.1:8554/cam#media=video"), ("cam".into(), "video".into()));
        assert_eq!(loopback("rtsp://127.0.0.1:8554/cam#media=video,audio").1, "");
        assert!(matches!(target("rtsp://127.0.0.1:8554/cam?video#media=audio"), Err(SpecError::Invalid(_))));
    }

    #[test]
    fn a_fingerprint_pins_an_rtsps_certificate_and_nothing_else_is_said_beside_it() {
        let pinned = camera(&format!("rtsps://cam/x#fingerprint=sha256:{DIGEST}#timeout=5"));
        assert_eq!(pinned.pin, Fingerprint::parse(DIGEST).ok());
        assert!(!pinned.verify);
        assert_eq!(camera("rtsps://cam/x").pin, None);
        for bad in [
            format!("rtsps://cam/x#fingerprint=sha256:{DIGEST}#verify"),
            format!("rtsps://cam/x#fingerprint={DIGEST}#insecure"),
            format!("rtsp://cam/x#fingerprint={DIGEST}"),
            "rtsps://cam/x#fingerprint=sha256:00".to_owned(),
            "rtsps://cam/x#fingerprint".to_owned(),
        ] {
            assert!(matches!(target(&bad), Err(SpecError::Invalid(_))), "{bad}");
        }
        let shown = format!("{pinned:?}");
        assert!(!shown.contains("admin"), "{shown}");
    }

    #[test]
    fn rtspx_is_tls_that_is_never_checked_and_dials_554_as_go2rtc_does() {
        let c = camera("rtspx://admin:pw@cam/live?x=1#timeout=5");
        assert!(c.tls && !c.verify, "{c:?}");
        assert_eq!((c.tls_port, c.scheme), (554, "rtspx"));
        // Once connected go2rtc names the scheme rtsps: so does the request line.
        assert_eq!(c.url.as_str(), "rtsps://cam/live?x=1");
        let secure = camera("rtsps://cam/live");
        assert_eq!((secure.tls_port, secure.scheme), (322, "rtsps"));
        assert_eq!(camera("rtsp://cam/live").scheme, "rtsp");
        assert_eq!(camera("rtspx://cam:8322/live").url.port(), Some(8322));
        assert!(camera("rtspx://cam/x#insecure").tls);
        for bad in ["rtspx://cam/x#verify", "rtspx://cam/x#verify=1#insecure"] {
            assert!(matches!(target(bad), Err(SpecError::Invalid(_))), "{bad}");
        }
        // Not our own relay, whatever the host and port.
        assert!(matches!(target("rtspx://127.0.0.1:8554/cam"), Ok(Target::Camera(_))));
    }

    #[test]
    fn the_options_that_say_how_it_is_read_are_parsed_with_the_url() {
        let c = camera("rtsp://cam/x#transport=tcp#media=video#backchannel=0");
        assert_eq!(c.transport.name(), "tcp");
        assert_eq!(c.media, MediaFilter { video: true, audio: false });
        assert_eq!(camera("rtsp://cam/x").media, MediaFilter::ALL);
        assert!(matches!(target("rtsp://cam/x#transport=udp"), Err(SpecError::Unsupported(_))));
        assert!(matches!(target("rtsp://cam/x#backchannel=1"), Err(SpecError::Unsupported(_))));
        assert!(matches!(target("rtsp://cam/x#media=text"), Err(SpecError::Invalid(_))));
        // A loopback relay takes none of it: the stream it names has its own.
        assert!(matches!(target("rtsp://127.0.0.1:8554/cam#transport=udp"), Ok(Target::Loopback { .. })));
    }

    #[test]
    fn loopback_hosts() {
        assert!(is_loopback_host("127.0.0.1"));
        assert!(is_loopback_host("[::1]"));
        assert!(is_loopback_host("localhost"));
        assert!(!is_loopback_host("192.168.1.1"));
        assert!(!is_loopback_host("localhost.evil.com"));
        assert!(!is_loopback_host("[::2]"));
    }
}
