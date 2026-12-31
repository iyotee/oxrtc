//! The grammar of a pulled WebRTC source (F29 WH1), in go2rtc's and
//! MediaMTX's own notations:
//!
//! - `webrtc:<url>` (go2rtc): `webrtc:http(s)://host/api/webrtc?src=x` is
//!   WHEP, `webrtc:ws(s)://host/api/ws?src=x` go2rtc's WebSocket, and
//!   `#format=` names a vendor's dialect;
//! - `whep://host/path` and `wheps://host/path` (MediaMTX): WHEP over HTTP and
//!   over TLS.
//!
//! Everything after the address is a `#key=value` fragment, read once, here,
//! into a [`PullOptions`]. A fragment nobody reads is refused naming the ones
//! that are read (go2rtc silently ignores an unknown one, and a typo then
//! plays as the default), a value out of range is refused with its bound, and
//! no refusal quotes a value: a token, a header and an ICE credential are
//! values.

use std::time::Duration;

use oxrtc_core::{
    Codec, Fingerprint, IcePolicy, IceServer, MediaFilter, MediaKind, PeerDirection, PeerMedia, Secret, SourceHeader,
    SourceSpec, SpecError,
};

use super::dialect::{Dialect, DialectKey, DialectRegistry, FORMATS, Signalling};
use super::ice::parse_ice_servers;

/// The fragments every dialect reads. A dialect's own are listed by
/// [`Dialect::fragments`].
pub const COMMON_FRAGMENTS: [&str; 17] = [
    "format",
    "token",
    "header",
    "timeout",
    "insecure",
    "fingerprint",
    "dtls_fingerprint",
    "stun_timeout",
    "handshake_timeout",
    "tracks_timeout",
    "trickle",
    "ice",
    "candidates",
    "media",
    "codecs",
    "ice_servers",
    "client_id",
];

/// Longest `#token=`, in bytes.
pub const MAX_TOKEN_BYTES: usize = 1024;
/// Longest `#client_id=`, in bytes.
pub const MAX_CLIENT_ID_BYTES: usize = 256;
/// Longest of the three connection timeouts a fragment may set, in seconds.
pub const MAX_PHASE_SECS: u64 = 120;
/// The stall timeout of a pulled source: no frame for this long ends the run
/// (go2rtc's own default for a producer).
pub const DEFAULT_STALL: Duration = Duration::from_secs(15);

/// Whether the offer waits for gathering to finish (`0`: go2rtc's complete
/// offer) or goes at once and trickles (`1`: MediaMTX's way). `auto` lets the
/// dialect choose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Trickle {
    /// The dialect's own choice.
    #[default]
    Auto,
    /// A complete offer, candidates in it.
    Off,
    /// The offer first, candidates after.
    On,
}

/// Which of the peer's candidates a session may dial (WP3 enforces it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Admission {
    /// Only candidates whose address class the signalling host's own allows:
    /// a public peer cannot make this server probe a private address.
    #[default]
    Strict,
    /// Any candidate the peer offers.
    Any,
}

/// What a source asked for, besides its address.
#[derive(Clone)]
pub struct PullOptions {
    spec: SourceSpec,
    /// No frame for this long ends a run.
    pub stall_timeout: Duration,
    /// `#token=`: sent as a bearer token.
    pub token: Option<Secret>,
    /// `#header=Name: value`, in order.
    pub headers: Vec<SourceHeader>,
    /// `#insecure`: the signalling's certificate is not checked.
    pub insecure: bool,
    /// `#fingerprint=`: the one signalling certificate allowed.
    pub tls_pin: Option<Fingerprint>,
    /// `#dtls_fingerprint=`: the one DTLS certificate the peer may present.
    pub dtls_pin: Option<Fingerprint>,
    /// `#stun_timeout=`, when it replaces the default.
    pub stun_timeout: Option<Duration>,
    /// `#handshake_timeout=`, when it replaces the default.
    pub handshake_timeout: Option<Duration>,
    /// `#tracks_timeout=`, when it replaces the default.
    pub tracks_timeout: Option<Duration>,
    /// `#trickle=`.
    pub trickle: Trickle,
    /// `#ice=`.
    pub ice_policy: IcePolicy,
    /// `#candidates=`.
    pub admission: Admission,
    /// `#media=`.
    pub media: MediaFilter,
    /// `#codecs=`: the codecs offered, when they are restricted.
    pub codecs: Option<Vec<Codec>>,
    /// `#ice_servers=`: this source's own servers.
    pub ice_servers: Vec<IceServer>,
    /// `#client_id=`: the identity a signalling service asks for.
    pub client_id: Option<String>,
}

impl PullOptions {
    /// The source text, for a dialect that reads fragments of its own.
    pub fn spec(&self) -> &SourceSpec {
        &self.spec
    }

    /// The media lines an offer asks for: video then audio, each as the
    /// core's [`oxrtc_core::want::PREFERENCE`] orders its codecs, limited by
    /// `#media=` and `#codecs=`. Only the codecs WebRTC carries and the core
    /// does: H.265 and H.264, Opus and G.711.
    pub fn offer_media(&self) -> Vec<PeerMedia> {
        let allowed = |wanted: &[Codec]| -> Vec<Codec> {
            let allowed: Vec<Codec> =
                wanted.iter().copied().filter(|c| self.codecs.as_ref().is_none_or(|only| only.contains(c))).collect();
            allowed
        };
        let mut lines = Vec::new();
        for (kind, wanted) in [
            (MediaKind::Video, &[Codec::H264, Codec::H265][..]),
            (MediaKind::Audio, &[Codec::Opus, Codec::Pcma, Codec::Pcmu][..]),
        ] {
            let codecs = oxrtc_core::want::preferred(kind, &allowed(wanted));
            if self.media.allows(kind) && !codecs.is_empty() {
                lines.push(PeerMedia { kind, direction: PeerDirection::RecvOnly, codecs });
            }
        }
        lines
    }
}

impl std::fmt::Debug for PullOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PullOptions").field("spec", &self.spec).finish_non_exhaustive()
    }
}

/// A parsed source: where it signals, with which dialect, with which options.
pub struct Parsed {
    /// The address with its real scheme (`whep://` read as `http://`).
    pub url: String,
    /// What picked the dialect.
    pub key: DialectKey,
    /// The dialect.
    pub dialect: std::sync::Arc<dyn Dialect>,
    /// The options.
    pub options: PullOptions,
}

fn invalid(reason: impl Into<String>) -> SpecError {
    SpecError::Invalid(reason.into())
}

/// The address, with its real scheme and the signalling it is.
fn address_of(spec: &SourceSpec) -> Result<(String, Signalling, bool), SpecError> {
    let (url, signalling) = match spec.scheme() {
        "whep" => (format!("http:{}", spec.target()), Signalling::Http),
        "wheps" => (format!("https:{}", spec.target()), Signalling::Http),
        _ => {
            let target = spec.target();
            let scheme = target.split_once("://").map_or("", |(scheme, _)| scheme);
            let signalling = match scheme.to_ascii_lowercase().as_str() {
                "http" | "https" => Signalling::Http,
                // go2rtc's spelling of `https` with `#insecure` (its milestone client takes it).
                "httpx" => {
                    let rest = target.get(scheme.len()..).unwrap_or_default();
                    return named(spec, format!("https{rest}"), Signalling::Http, true);
                }
                "ws" | "wss" => Signalling::Ws,
                _ => {
                    return Err(invalid(
                        "a webrtc: source is webrtc:http(s)://host/... (WHEP) or webrtc:ws(s)://host/... (go2rtc's WebSocket)",
                    ));
                }
            };
            (target.to_owned(), signalling)
        }
    };
    named(spec, url, signalling, false)
}

/// An address that names a host, and whether its scheme asked for no
/// certificate check.
fn named(
    spec: &SourceSpec,
    url: String,
    signalling: Signalling,
    unverified: bool,
) -> Result<(String, Signalling, bool), SpecError> {
    let authority = url.split_once("://").map_or("", |(_, rest)| rest).split(['/', '?']).next().unwrap_or_default();
    let host = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    if host.is_empty() || host.starts_with(':') {
        return Err(invalid(format!(
            "a {} source names a host: {}://host[:port]/path",
            spec.scheme(),
            scheme_of(&url)
        )));
    }
    Ok((url, signalling, unverified))
}

fn scheme_of(url: &str) -> &str {
    url.split_once("://").map_or("", |(scheme, _)| scheme)
}

/// The dialect `#format=` and the address pick.
fn dialect_of(
    spec: &SourceSpec,
    signalling: Signalling,
    registry: &DialectRegistry,
) -> Result<(DialectKey, std::sync::Arc<dyn Dialect>), SpecError> {
    let mut formats = spec.fragment_all("format");
    let format = formats.next();
    if formats.next().is_some() {
        return Err(invalid("#format is given once"));
    }
    let key = match format {
        None => DialectKey::plain(signalling),
        Some(_) if spec.scheme() != "webrtc" => {
            return Err(invalid("#format belongs to webrtc:, whep:// and wheps:// are WHEP"));
        }
        Some(name) => {
            let Some(&(known, belongs, step)) = FORMATS.iter().find(|(known, _, _)| *known == name) else {
                let names: Vec<&str> = FORMATS.iter().map(|(known, _, _)| *known).collect();
                return Err(invalid(format!("#format is one of {}", names.join(", "))));
            };
            if belongs != signalling {
                return Err(invalid(format!(
                    "#format={known} is for {}:// addresses, this one is {}://",
                    if belongs == Signalling::Http { "http(s)" } else { "ws(s)" },
                    if signalling == Signalling::Http { "http(s)" } else { "ws(s)" },
                )));
            }
            let key = DialectKey::vendor(signalling, known);
            if registry.get(key).is_none() {
                return Err(SpecError::Unsupported(format!(
                    "#format={known} is built by step {step} of F29 and is not in this build"
                )));
            }
            key
        }
    };
    let dialect = registry.get(key).ok_or_else(|| invalid(format!("no dialect for {key} in this build")))?;
    Ok((key, dialect))
}

/// Exactly one value of `key`, if there is one.
fn single<'a>(spec: &'a SourceSpec, key: &'a str) -> Result<Option<&'a str>, SpecError> {
    let mut values = spec.fragment_all(key);
    let first = values.next();
    if values.next().is_some() {
        return Err(invalid(format!("#{key} is given once")));
    }
    Ok(first)
}

fn phase(spec: &SourceSpec, key: &str) -> Result<Option<Duration>, SpecError> {
    let Some(raw) = single(spec, key)? else { return Ok(None) };
    match raw.parse::<u64>() {
        Ok(secs) if (1..=MAX_PHASE_SECS).contains(&secs) => Ok(Some(Duration::from_secs(secs))),
        _ => Err(invalid(format!("#{key} is whole seconds, 1 to {MAX_PHASE_SECS}"))),
    }
}

fn printable(text: &str, bound: usize) -> bool {
    !text.is_empty() && text.len() <= bound && text.bytes().all(|b| matches!(b, 0x21..=0x7E))
}

fn codecs_of(spec: &SourceSpec) -> Result<Option<Vec<Codec>>, SpecError> {
    let Some(raw) = single(spec, "codecs")? else { return Ok(None) };
    let mut codecs = Vec::new();
    for name in raw.split(',') {
        let codec = Codec::parse(name.trim())
            .filter(|c| matches!(c, Codec::H264 | Codec::H265 | Codec::Opus | Codec::Pcma | Codec::Pcmu))
            .ok_or_else(|| invalid("#codecs lists h264, h265, opus, pcma, pcmu"))?;
        if !codecs.contains(&codec) {
            codecs.push(codec);
        }
    }
    Ok(Some(codecs))
}

fn options_of(spec: &SourceSpec, dialect: &dyn Dialect) -> Result<PullOptions, SpecError> {
    for (key, _) in spec.fragments() {
        if !COMMON_FRAGMENTS.contains(&key) && !dialect.fragments().contains(&key) {
            let mut known: Vec<&str> = COMMON_FRAGMENTS.iter().chain(dialect.fragments()).copied().collect();
            known.sort_unstable();
            return Err(invalid(format!(
                "unknown option #{}; a {} source takes {}",
                key.chars().take(32).collect::<String>(),
                dialect.name(),
                known.join(", ")
            )));
        }
    }
    let token = match single(spec, "token")? {
        None => None,
        Some(token) if printable(token, MAX_TOKEN_BYTES) => Some(Secret::new(token)),
        Some(_) => {
            return Err(invalid(format!("#token is printable ASCII with no space, at most {MAX_TOKEN_BYTES} bytes")));
        }
    };
    let headers = spec.headers()?;
    if token.is_some() && headers.iter().any(|h| h.name.eq_ignore_ascii_case("authorization")) {
        return Err(invalid("#token and an Authorization #header both set the credential: give one"));
    }
    let insecure = spec.flag("insecure");
    let tls_pin = spec.fingerprint()?;
    if insecure && tls_pin.is_some() {
        return Err(invalid("#insecure and #fingerprint contradict each other: give one"));
    }
    let dtls_pin = single(spec, "dtls_fingerprint")?
        .map(Fingerprint::parse)
        .transpose()
        .map_err(|_| invalid("#dtls_fingerprint is a SHA-256 digest: sha256:<64 hexadecimal digits>"))?;
    let trickle = match single(spec, "trickle")? {
        None | Some("auto") => Trickle::Auto,
        Some("0" | "false") => Trickle::Off,
        Some("1" | "true") => Trickle::On,
        Some(_) => return Err(invalid("#trickle is auto, 0 or 1")),
    };
    let ice_policy = match single(spec, "ice")? {
        None => IcePolicy::All,
        Some(name) => IcePolicy::parse(name).ok_or_else(|| invalid("#ice is all or relay"))?,
    };
    let admission = match single(spec, "candidates")? {
        None | Some("strict") => Admission::Strict,
        Some("any") => Admission::Any,
        Some(_) => return Err(invalid("#candidates is strict or any")),
    };
    let client_id = match single(spec, "client_id")? {
        None => None,
        Some(id) if printable(id, MAX_CLIENT_ID_BYTES) => Some(id.to_owned()),
        Some(_) => return Err(invalid(format!("#client_id is printable ASCII, at most {MAX_CLIENT_ID_BYTES} bytes"))),
    };
    let ice_servers = single(spec, "ice_servers")?.map(parse_ice_servers).transpose()?.unwrap_or_default();
    single(spec, "timeout")?;
    let options = PullOptions {
        stall_timeout: spec.timeout(DEFAULT_STALL)?,
        token,
        headers,
        insecure,
        tls_pin,
        dtls_pin,
        stun_timeout: phase(spec, "stun_timeout")?,
        handshake_timeout: phase(spec, "handshake_timeout")?,
        tracks_timeout: phase(spec, "tracks_timeout")?,
        trickle,
        ice_policy,
        admission,
        media: spec.media_filter()?,
        codecs: codecs_of(spec)?,
        ice_servers,
        client_id,
        spec: spec.clone(),
    };
    if options.offer_media().is_empty() {
        return Err(invalid("#media and #codecs leave nothing to pull"));
    }
    Ok(options)
}

/// Reads a source of the `webrtc`, `whep` or `wheps` scheme.
pub fn parse(spec: &SourceSpec, registry: &DialectRegistry) -> Result<Parsed, SpecError> {
    let (url, signalling, unverified) = address_of(spec)?;
    let (key, dialect) = dialect_of(spec, signalling, registry)?;
    let mut options = options_of(spec, dialect.as_ref())?;
    options.insecure |= unverified && options.tls_pin.is_none();
    dialect.validate(&options)?;
    Ok(Parsed { url, key, dialect, options })
}

#[cfg(test)]
#[path = "spec_tests.rs"]
mod tests;
