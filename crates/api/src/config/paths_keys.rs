//! The key table of `paths:` and `pathDefaults:`: every key of MediaMTX
//! 1.21.3's `Path` struct (`internal/conf/path.go`) with its family, its value
//! kind and its default, plus oxrtc's own additions.
//!
//! Registering a key is one line of [`KEYS`]; the parser, the unknown-key
//! suggestion, the defaults and the documentation test all read this table.
//! The defaults are the text MediaMTX's `setDefaults` gives (or its zero
//! value), written in the file's own syntax and parsed by the same code that
//! reads a file (a test holds the two together).

/// What a key's value is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `yes`/`no`/`on`/`off`/`true`/`false`.
    Bool,
    /// A whole number, possibly negative.
    Int,
    /// A whole number of at least 0.
    Uint,
    /// A number.
    Float,
    /// A string.
    Text,
    /// A string that is a secret (a passphrase, a bearer token): shown as `<redacted>`.
    Secret,
    /// A string that is a URL and may carry a credential: shown redacted.
    Url,
    /// A duration string (`10s`, `1d`).
    Duration,
    /// A size string (`50M`).
    Size,
    /// A string from a closed set.
    Enum(&'static [&'static str]),
    /// A user name or a password (plain, `sha256:`, `argon2:`): a secret.
    Credential,
    /// A list of IP addresses or networks.
    Networks,
    /// A list of whole numbers.
    Uints,
    /// A list of numbers.
    Floats,
    /// A string or a list of strings.
    Strings,
    /// The `forward:` list of maps.
    Forward,
    /// The `alwaysAvailableTracks:` list of maps.
    Tracks,
}

/// The family a key belongs to: the lane that serves it (plan 3.7, PF3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Family {
    /// General: the source, on demand, readers, timestamps.
    General,
    /// Always available (F24).
    AlwaysAvailable,
    /// Forward (F25).
    Forward,
    /// Record (F19).
    Record,
    /// Authentication, the deprecated per-path credentials (F20).
    Auth,
    /// Publisher source (override, SRT, RTSP demux).
    Publisher,
    /// RTSP source (F13).
    RtspSource,
    /// MPEG-TS source (F14).
    MpegTs,
    /// RTP source (F14).
    Rtp,
    /// MoQ source (F36).
    Moq,
    /// WHEP source (F29).
    Whep,
    /// Redirect source.
    Redirect,
    /// Raspberry Pi camera source (F31).
    RpiCamera,
    /// Hooks (F23, F17).
    Hooks,
    /// oxrtc's own additions.
    Oxrtc,
}

impl Family {
    /// The name the documentation uses.
    pub const fn name(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::AlwaysAvailable => "always available",
            Self::Forward => "forward",
            Self::Record => "record",
            Self::Auth => "authentication",
            Self::Publisher => "publisher",
            Self::RtspSource => "RTSP source",
            Self::MpegTs => "MPEG-TS source",
            Self::Rtp => "RTP source",
            Self::Moq => "MoQ source",
            Self::Whep => "WHEP source",
            Self::Redirect => "redirect",
            Self::RpiCamera => "Raspberry Pi camera",
            Self::Hooks => "hooks",
            Self::Oxrtc => "oxrtc",
        }
    }
}

/// How a key is deprecated in MediaMTX, if it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Deprecated {
    /// Not deprecated.
    No,
    /// Replaced by the named key (MediaMTX copies the value over).
    ReplacedBy(&'static str),
    /// Replaced by the named key with the opposite meaning.
    Inverted(&'static str),
    /// Accepted, no effect.
    NoEffect,
    /// A feature kept for now (`fallback`).
    Feature(&'static str),
}

/// One key of a path.
#[derive(Clone, Copy, Debug)]
pub struct KeySpec {
    /// The key, in MediaMTX's camelCase.
    pub name: &'static str,
    /// The family.
    pub family: Family,
    /// The value kind.
    pub kind: Kind,
    /// The default, in the file's syntax (`""` is the empty string or unset).
    pub default: &'static str,
    /// MediaMTX's deprecation of the key.
    pub deprecated: Deprecated,
}

macro_rules! key {
    ($name:literal, $family:ident, $kind:expr, $default:literal) => {
        KeySpec { name: $name, family: Family::$family, kind: $kind, default: $default, deprecated: Deprecated::No }
    };
    ($name:literal, $family:ident, $kind:expr, $default:literal, $dep:expr) => {
        KeySpec { name: $name, family: Family::$family, kind: $kind, default: $default, deprecated: $dep }
    };
}

use Deprecated::{Feature, Inverted, NoEffect, ReplacedBy};
use Kind::{
    Bool, Credential, Duration, Enum, Float, Floats, Forward, Int, Networks, Secret, Size, Strings, Text, Tracks, Uint,
    Uints, Url,
};

/// The values of `rtspTransport` and `sourceProtocol`.
pub const RTSP_TRANSPORTS: &[&str] = &["udp", "multicast", "tcp", "automatic"];
/// The values of `recordFormat`.
pub const RECORD_FORMATS: &[&str] = &["fmp4", "mpegts"];
/// The values of `rtspRangeType`.
pub const RTSP_RANGE_TYPES: &[&str] = &["", "clock", "npt", "smpte"];
/// The values of `moqTransport`.
pub const MOQ_TRANSPORTS: &[&str] = &["", "quic", "webtransport"];

/// Every key of a path, in MediaMTX's order (its struct), then oxrtc's.
pub const KEYS: &[KeySpec] = &[
    // General
    key!("source", General, Url, "publisher"),
    key!("sourceFingerprint", General, Text, ""),
    key!("sourceOnDemand", General, Bool, "no"),
    key!("sourceOnDemandStartTimeout", General, Duration, "10s"),
    key!("sourceOnDemandCloseAfter", General, Duration, "10s"),
    key!("maxReaders", General, Int, "0"),
    key!("srtReadPassphrase", General, Secret, ""),
    key!("fallback", General, Text, "", Feature("the 'fallback' feature is deprecated, use 'alwaysAvailable' instead")),
    key!("useAbsoluteTimestamp", General, Bool, "no"),
    // Always available
    key!("alwaysAvailable", AlwaysAvailable, Bool, "no"),
    key!("alwaysAvailableTracks", AlwaysAvailable, Tracks, "[]"),
    key!("alwaysAvailableFile", AlwaysAvailable, Text, ""),
    key!("alwaysAvailableRecorded", AlwaysAvailable, Bool, "yes"),
    // Forward
    key!("forward", Forward, Forward, "[]"),
    // Record
    key!("record", Record, Bool, "no"),
    key!("playback", Record, Bool, "no", NoEffect),
    key!("recordPath", Record, Text, "./recordings/%path/%Y-%m-%d_%H-%M-%S-%f_%z"),
    key!("recordFormat", Record, Enum(RECORD_FORMATS), "fmp4"),
    key!("recordPartDuration", Record, Duration, "1s"),
    key!("recordMaxPartSize", Record, Size, "50M"),
    key!("recordSegmentDuration", Record, Duration, "1h"),
    key!("recordDeleteAfter", Record, Duration, "1d"),
    // Authentication (deprecated in MediaMTX, still read)
    key!("publishUser", Auth, Credential, ""),
    key!("publishPass", Auth, Credential, ""),
    key!("publishIPs", Auth, Networks, "[]"),
    key!("readUser", Auth, Credential, ""),
    key!("readPass", Auth, Credential, ""),
    key!("readIPs", Auth, Networks, "[]"),
    // Publisher source
    key!("overridePublisher", Publisher, Bool, "yes"),
    key!("disablePublisherOverride", Publisher, Bool, "no", Inverted("overridePublisher")),
    key!("srtPublishPassphrase", Publisher, Secret, ""),
    key!("rtspDemuxMpegts", Publisher, Bool, "no"),
    // RTSP source
    key!("rtspTransport", RtspSource, Enum(RTSP_TRANSPORTS), "automatic"),
    key!("rtspAnyPort", RtspSource, Bool, "no"),
    key!("sourceProtocol", RtspSource, Enum(RTSP_TRANSPORTS), "automatic", ReplacedBy("rtspTransport")),
    key!("sourceAnyPortEnable", RtspSource, Bool, "no", ReplacedBy("rtspAnyPort")),
    key!("rtspRangeType", RtspSource, Enum(RTSP_RANGE_TYPES), ""),
    key!("rtspRangeStart", RtspSource, Text, ""),
    key!("rtspScale", RtspSource, Text, ""),
    key!("rtspUDPReadBufferSize", RtspSource, Uint, "0", NoEffect),
    key!("rtspUDPSourcePortRange", RtspSource, Uints, "[32768, 60999]"),
    // MPEG-TS source
    key!("mpegtsUDPReadBufferSize", MpegTs, Uint, "0", NoEffect),
    // RTP source
    key!("rtpSDP", Rtp, Text, ""),
    key!("rtpUDPReadBufferSize", Rtp, Uint, "0", NoEffect),
    // MoQ source
    key!("moqTransport", Moq, Enum(MOQ_TRANSPORTS), "quic"),
    // WHEP source
    key!("whepBearerToken", Whep, Secret, ""),
    key!("whepSTUNGatherTimeout", Whep, Duration, "5s"),
    key!("whepHandshakeTimeout", Whep, Duration, "10s"),
    key!("whepTrackGatherTimeout", Whep, Duration, "2s"),
    // Redirect source
    key!("sourceRedirect", Redirect, Text, ""),
    // Raspberry Pi camera source
    key!("rpiCameraCamID", RpiCamera, Uint, "0"),
    key!("rpiCameraSecondary", RpiCamera, Bool, "no"),
    key!("rpiCameraWidth", RpiCamera, Uint, "1920"),
    key!("rpiCameraHeight", RpiCamera, Uint, "1080"),
    key!("rpiCameraHFlip", RpiCamera, Bool, "no"),
    key!("rpiCameraVFlip", RpiCamera, Bool, "no"),
    key!("rpiCameraBrightness", RpiCamera, Float, "0"),
    key!("rpiCameraContrast", RpiCamera, Float, "1"),
    key!("rpiCameraSaturation", RpiCamera, Float, "1"),
    key!("rpiCameraSharpness", RpiCamera, Float, "1"),
    key!("rpiCameraExposure", RpiCamera, Text, "normal"),
    key!("rpiCameraAWB", RpiCamera, Text, "auto"),
    key!("rpiCameraAWBGains", RpiCamera, Floats, "[0, 0]"),
    key!("rpiCameraDenoise", RpiCamera, Text, "off"),
    key!("rpiCameraShutter", RpiCamera, Uint, "0"),
    key!("rpiCameraMetering", RpiCamera, Text, "centre"),
    key!("rpiCameraGain", RpiCamera, Float, "0"),
    key!("rpiCameraEV", RpiCamera, Float, "0"),
    key!("rpiCameraROI", RpiCamera, Text, ""),
    key!("rpiCameraHDR", RpiCamera, Bool, "no"),
    key!("rpiCameraTuningFile", RpiCamera, Text, ""),
    key!("rpiCameraMode", RpiCamera, Text, ""),
    key!("rpiCameraFPS", RpiCamera, Float, "30"),
    key!("rpiCameraAfMode", RpiCamera, Text, "continuous"),
    key!("rpiCameraAfRange", RpiCamera, Text, "normal"),
    key!("rpiCameraAfSpeed", RpiCamera, Text, "normal"),
    key!("rpiCameraLensPosition", RpiCamera, Float, "0"),
    key!("rpiCameraAfWindow", RpiCamera, Text, ""),
    key!("rpiCameraFlickerPeriod", RpiCamera, Uint, "0"),
    key!("rpiCameraTextOverlayEnable", RpiCamera, Bool, "no"),
    key!("rpiCameraTextOverlay", RpiCamera, Text, "%Y-%m-%d %H:%M:%S - MediaMTX"),
    key!("rpiCameraCodec", RpiCamera, Text, "auto"),
    key!("rpiCameraIDRPeriod", RpiCamera, Uint, "60"),
    key!("rpiCameraBitrate", RpiCamera, Uint, "5000000"),
    key!("rpiCameraProfile", RpiCamera, Text, "", ReplacedBy("rpiCameraHardwareH264Profile")),
    key!("rpiCameraLevel", RpiCamera, Text, "", ReplacedBy("rpiCameraHardwareH264Level")),
    key!("rpiCameraHardwareH264Profile", RpiCamera, Text, "", ReplacedBy("rpiCameraH264Profile")),
    key!("rpiCameraHardwareH264Level", RpiCamera, Text, "", ReplacedBy("rpiCameraH264Level")),
    key!("rpiCameraSoftwareH264Profile", RpiCamera, Text, "", ReplacedBy("rpiCameraH264Profile")),
    key!("rpiCameraSoftwareH264Level", RpiCamera, Text, "", ReplacedBy("rpiCameraH264Level")),
    key!("rpiCameraH264Profile", RpiCamera, Text, "auto"),
    key!("rpiCameraH264Level", RpiCamera, Text, "4.1"),
    key!("rpiCameraJPEGQuality", RpiCamera, Uint, "0", ReplacedBy("rpiCameraMJPEGQuality")),
    key!("rpiCameraMJPEGQuality", RpiCamera, Uint, "60"),
    // Hooks
    key!("runOnInit", Hooks, Text, ""),
    key!("runOnInitRestart", Hooks, Bool, "no"),
    key!("runOnDemand", Hooks, Text, ""),
    key!("runOnDemandRestart", Hooks, Bool, "no"),
    key!("runOnDemandStartTimeout", Hooks, Duration, "10s"),
    key!("runOnDemandCloseAfter", Hooks, Duration, "10s"),
    key!("runOnUnDemand", Hooks, Text, ""),
    key!("runOnAvailable", Hooks, Text, ""),
    key!("runOnAvailableRestart", Hooks, Bool, "no"),
    key!("runOnUnavailable", Hooks, Text, ""),
    key!("runOnReady", Hooks, Text, "", ReplacedBy("runOnAvailable")),
    key!("runOnReadyRestart", Hooks, Bool, "no", ReplacedBy("runOnAvailableRestart")),
    key!("runOnNotReady", Hooks, Text, "", ReplacedBy("runOnUnavailable")),
    key!("runOnOnline", Hooks, Text, ""),
    key!("runOnOnlineRestart", Hooks, Bool, "no"),
    key!("runOnOffline", Hooks, Text, ""),
    key!("runOnRead", Hooks, Text, ""),
    key!("runOnReadRestart", Hooks, Bool, "no"),
    key!("runOnUnread", Hooks, Text, ""),
    key!("runOnRecordSegmentCreate", Hooks, Text, ""),
    key!("runOnRecordSegmentComplete", Hooks, Text, ""),
    // oxrtc's own (D(A)..D(E) of plan N-PATHS-REGEX)
    key!("sources", Oxrtc, Strings, "[]"),
    key!("allowCaptureInHost", Oxrtc, Bool, "no"),
    key!("captureHosts", Oxrtc, Strings, "[]"),
    key!("maxDynamic", Oxrtc, Uint, "0"),
];

/// The spec of a key, or `None` for a key MediaMTX and oxrtc do not have.
pub fn spec(name: &str) -> Option<&'static KeySpec> {
    KEYS.iter().find(|k| k.name == name)
}

/// The edit distance of two keys, case ignored (for the suggestion of an
/// unknown key).
fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.to_lowercase().chars().collect();
    let b: Vec<char> = b.to_lowercase().chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut diagonal = row.first().copied().unwrap_or(0);
        if let Some(first) = row.first_mut() {
            *first = i + 1;
        }
        for (j, cb) in b.iter().enumerate() {
            let above = row.get(j + 1).copied().unwrap_or(0);
            let left = row.get(j).copied().unwrap_or(0);
            let cost = usize::from(ca != cb);
            if let Some(cell) = row.get_mut(j + 1) {
                *cell = (diagonal + cost).min(above + 1).min(left + 1);
            }
            diagonal = above;
        }
    }
    row.last().copied().unwrap_or(0)
}

/// The known key closest to `typo`, when one is close enough to be what was
/// meant (a third of its length, at least one edit).
pub fn closest(typo: &str) -> Option<&'static str> {
    let (distance, name) = KEYS.iter().map(|k| (distance(typo, k.name), k.name)).min()?;
    (distance <= 1.max(typo.chars().count() / 3)).then_some(name)
}
