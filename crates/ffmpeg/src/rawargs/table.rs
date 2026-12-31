//! The options an inline `#raw=` or `#input=` may carry, each with the kind
//! of value it takes. An option that is not here is refused; the ones that
//! exist in FFmpeg and are refused for good say why.

/// What a value looks like.
#[derive(Clone, Copy, Debug)]
pub(super) enum Kind {
    /// No value.
    Flag,
    /// A whole number between the bounds.
    Int(i64, i64),
    /// A decimal number between the bounds.
    Float(f64, f64),
    /// `WxH`.
    Size,
    /// `2000k`, `1M`, `128000`.
    Bitrate,
    /// Seconds or `[HH:]MM:SS[.ms]`.
    Time,
    /// A frame rate.
    Rate,
    /// One of the listed words.
    Word(&'static [&'static str]),
    /// A name of `[A-Za-z0-9_]{1,24}` (a pixel format, a DeckLink mode).
    Name,
    /// Names joined by `+` or `-` (`nobuffer+discardcorrupt`), from the list.
    Flags(&'static [&'static str]),
    /// A codec name, for the encoder (or `copy`) of the stream kind.
    Encoder,
    /// `0:v:N`, `0:a:N`, `0:v`, `0:a`, with an optional `?`.
    Map,
    /// A video filter chain.
    VideoFilter,
    /// An audio filter chain.
    AudioFilter,
    /// `name=value` pairs joined by `:` (`level=5.1:high-tier=0`) of the
    /// encoder's settings that name no file.
    Pairs(Params),
    /// A user agent: letters, digits and `._/-`, starting with a letter or digit.
    Agent,
    /// A time in microseconds, or the plan's `{timeout}` placeholder.
    Timeout,
    /// An input format of the short list (`-f`).
    Demuxer,
}

/// Where an option may stand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Scope {
    /// In `#raw=` (output side) only.
    Output,
    /// In `#input=`, before `-i`, only.
    Input,
    /// Both.
    Both,
}

/// One option of the table. `spec`: a stream specifier (`:v`, `:a:0`) may follow.
pub(super) struct Def {
    pub name: &'static str,
    pub kind: Kind,
    pub scope: Scope,
    pub spec: bool,
    /// May be given more than once (`-map`).
    pub repeat: bool,
}

const fn def(name: &'static str, kind: Kind, scope: Scope, spec: bool) -> Def {
    Def { name, kind, scope, spec, repeat: false }
}

const PRESETS: &[&str] = &[
    "ultrafast",
    "superfast",
    "veryfast",
    "faster",
    "fast",
    "medium",
    "slow",
    "slower",
    "veryslow",
    "placebo",
    "default",
    "hp",
    "hq",
    "bd",
    "ll",
    "llhq",
    "llhp",
    "lossless",
    "losslesshp",
    "p1",
    "p2",
    "p3",
    "p4",
    "p5",
    "p6",
    "p7",
    "balanced",
    "speed",
    "quality",
];
const TUNES: &[&str] = &[
    "film",
    "animation",
    "grain",
    "stillimage",
    "fastdecode",
    "zerolatency",
    "psnr",
    "ssim",
    "hq",
    "ll",
    "ull",
    "lossless",
];
const PROFILES: &[&str] = &[
    "baseline",
    "constrained_baseline",
    "main",
    "high",
    "constrained_high",
    "extended",
    "high10",
    "high422",
    "high444",
    "main10",
    "main12",
    "main444-8",
    "rext",
    "0",
    "1",
    "2",
    "3",
    "4",
    "5",
];
const LEVELS: &[&str] = &[
    "auto", "1", "1b", "1.1", "1.2", "1.3", "2", "2.1", "2.2", "3", "3.1", "3.2", "4", "4.1", "4.2", "5", "5.1", "5.2",
    "6", "6.1", "6.2", "30", "31", "40", "41", "42", "50", "51", "52",
];
const FPS_MODES: &[&str] = &["passthrough", "cfr", "vfr", "drop", "auto", "0", "1", "2"];
const TRANSPORTS: &[&str] = &["tcp", "udp", "udp_multicast"];
const RTSP_FLAGS: &[&str] = &["prefer_tcp", "filter_src"];
const APPLICATIONS: &[&str] = &["voip", "audio", "lowdelay"];
const VBR: &[&str] = &["off", "on", "constrained"];
const THREAD_TYPES: &[&str] = &["frame", "slice", "slice+frame", "frame+slice"];
const LOG_LEVELS: &[&str] = &["quiet", "panic", "fatal", "error", "warning", "info", "verbose"];
const MEDIA_TYPES: &[&str] = &["video", "audio", "video+audio", "audio+video"];
const FFLAGS: &[&str] = &["nobuffer", "discardcorrupt", "genpts", "igndts", "ignidx", "fastseek", "flush_packets"];
const FLAGS: &[&str] = &["low_delay", "global_header", "loop", "ilme", "ildct", "output_corrupt"];
const BOOL: &[&str] = &["0", "1"];

/// The demuxers `#input=` may name with `-f`. `lavfi` is the virtual
/// sources' own (FFIN5), not an operator's.
pub(super) const DEMUXERS: &[&str] = &["v4l2", "alsa", "dshow", "avfoundation", "gdigrab", "x11grab", "decklink"];

use super::params::Encoder as Params;
use Kind::{
    AudioFilter, Bitrate, Encoder, Flag, Flags, Float, Int, Map, Name, Pairs, Rate, Size, Time, VideoFilter, Word,
};
use Scope::{Both, Input, Output};

/// Every option of the table, in the order the error text lists them.
pub(super) static OPTIONS: &[Def] = &[
    def("an", Flag, Output, false),
    def("vn", Flag, Output, false),
    def("sn", Flag, Output, false),
    def("dn", Flag, Output, false),
    def("shortest", Flag, Output, false),
    def("nostats", Flag, Both, false),
    def("nostdin", Flag, Both, false),
    def("hide_banner", Flag, Both, false),
    def("re", Flag, Input, false),
    def("g", Int(0, 10_000), Output, true),
    def("bf", Int(0, 16), Output, true),
    def("refs", Int(0, 16), Output, true),
    def("keyint_min", Int(0, 10_000), Output, true),
    def("sc_threshold", Int(0, 1000), Output, true),
    def("slices", Int(0, 64), Output, true),
    def("threads", Int(0, 64), Output, true),
    def("sei", Int(0, 1), Output, true),
    def("force_duplicated_matrix", Int(0, 1), Output, true),
    def("qmin", Int(0, 69), Output, true),
    def("qmax", Int(0, 1024), Output, true),
    def("ac", Int(1, 8), Both, true),
    def("ar", Int(4000, 192_000), Both, true),
    def("cutoff", Int(0, 20_000), Output, true),
    def("compression_level", Int(0, 12), Output, true),
    def("min_comp", Float(0.0, 10.0), Output, true),
    def("crf", Float(0.0, 51.0), Output, true),
    def("q", Float(0.0, 100.0), Output, true),
    def("qscale", Float(0.0, 100.0), Output, true),
    def("b", Bitrate, Output, true),
    def("maxrate", Bitrate, Output, true),
    def("minrate", Bitrate, Output, true),
    def("bufsize", Bitrate, Output, true),
    def("s", Size, Output, true),
    def("video_size", Size, Input, false),
    def("r", Rate, Both, true),
    def("framerate", Rate, Input, false),
    def("ss", Time, Both, false),
    def("t", Time, Both, false),
    def("to", Time, Output, false),
    def("preset", Word(PRESETS), Output, true),
    def("tune", Word(TUNES), Output, true),
    def("profile", Word(PROFILES), Output, true),
    def("level", Word(LEVELS), Output, true),
    def("pix_fmt", Name, Output, true),
    def("pixel_format", Name, Input, false),
    def("input_format", Name, Input, false),
    def("format_code", Name, Input, false),
    def("fps_mode", Word(FPS_MODES), Output, true),
    def("vsync", Word(FPS_MODES), Output, false),
    def("application", Word(APPLICATIONS), Output, true),
    def("vbr", Word(VBR), Output, true),
    def("thread_type", Word(THREAD_TYPES), Output, true),
    def("loglevel", Word(LOG_LEVELS), Both, false),
    def("rtsp_transport", Word(TRANSPORTS), Input, false),
    def("rtsp_flags", Word(RTSP_FLAGS), Input, false),
    def("allowed_media_types", Word(MEDIA_TYPES), Input, false),
    def("use_wallclock_as_timestamps", Word(BOOL), Input, false),
    def("async", Int(0, 1000), Output, false),
    def("fflags", Flags(FFLAGS), Both, false),
    def("flags", Flags(FLAGS), Both, true),
    def("user_agent", Kind::Agent, Input, false),
    def("timeout", Kind::Timeout, Input, false),
    def("rw_timeout", Kind::Timeout, Input, false),
    def("stimeout", Kind::Timeout, Input, false),
    def("probesize", Int(32, 100_000_000), Input, false),
    def("analyzeduration", Int(0, 60_000_000), Input, false),
    def("fpsprobesize", Int(0, 1000), Input, false),
    def("thread_queue_size", Int(1, 65_536), Input, false),
    def("max_delay", Int(0, 10_000_000), Input, false),
    def("stream_loop", Int(-1, 1000), Input, false),
    def("readrate", Float(0.001, 100.0), Input, false),
    def("readrate_initial_burst", Float(0.0, 3600.0), Input, false),
    def("c", Encoder, Output, true),
    def("codec", Encoder, Output, true),
    def("x264-params", Pairs(Params::X264), Output, false),
    def("x264opts", Pairs(Params::X264), Output, false),
    def("x265-params", Pairs(Params::X265), Output, false),
    def("vf", VideoFilter, Output, false),
    def("af", AudioFilter, Output, false),
    Def { name: "map", kind: Map, scope: Output, spec: false, repeat: true },
    def("f", Kind::Demuxer, Input, false),
];

/// Options that exist in FFmpeg and are refused for good, with the reason.
pub(super) const REFUSED: &[(&str, &str)] = &[
    ("i", "an input is the source's own; an input template names it with {input}"),
    ("filter_complex", "a filter graph can read a file or open a connection"),
    ("lavfi", "a filter graph can read a file or open a connection"),
    ("filter_script", "it reads a file"),
    ("y", "it overwrites a file"),
    ("n", "it names a file"),
    ("protocol_whitelist", "it widens what FFmpeg may open"),
    ("headers", "it sets an HTTP header"),
    ("metadata", "it writes to the output"),
    ("attach", "it reads a file"),
    ("dump_attachment", "it writes a file"),
    ("passlogfile", "it names a file"),
    ("pass", "it writes a file"),
    ("report", "it writes a file"),
    ("sdp_file", "it writes a file"),
    ("vstats", "it writes a file"),
    ("vstats_file", "it writes a file"),
    ("dump", "it writes packets to the log"),
    ("hex", "it writes packets to the log"),
    ("tls_verify", "it weakens a check"),
    ("cert_file", "it reads a file"),
    ("key_file", "it reads a file"),
    ("ca_file", "it reads a file"),
    ("cookies", "it names a file or a header"),
    ("method", "it changes the HTTP method"),
    ("post_data", "it sends data"),
    ("listen", "it opens a port"),
    ("max_streams", "it is the server's own bound"),
    ("filter_threads", "it is the server's own bound"),
    ("init_hw_device", "hardware belongs to #hardware="),
    ("hwaccel", "hardware belongs to #hardware="),
    ("hwaccel_device", "hardware belongs to #hardware="),
    ("hwaccel_output_format", "hardware belongs to #hardware="),
    ("filter_hw_device", "hardware belongs to #hardware="),
    ("sws_flags", "scaling flags belong to the scale filter"),
    ("override_ffserver", "it is obsolete"),
    ("bsf", "bitstream filters are not offered"),
    ("movflags", "the output is the server's own"),
    ("fs", "the output is the server's own"),
    ("t_out", "the output is the server's own"),
    ("timelimit", "it is the server's own bound"),
    ("stats_period", "it is the server's own"),
    ("progress", "it opens a file or a URL"),
    ("loop", "it is a source fragment (#loop=)"),
];

/// The option an argument names, its base name and the specifier it carries.
///
/// `-c:v` is `c` with specifier `v`; `-b:a:0` is `b` with `a:0`.
pub(super) fn lookup(argument: &str) -> Option<&'static Def> {
    let word = argument.strip_prefix('-')?;
    let (base, spec) = match word.split_once(':') {
        Some((base, spec)) => (base, spec),
        None => (word, ""),
    };
    let def = OPTIONS.iter().find(|d| d.name == base)?;
    if spec.is_empty() && word.contains(':') {
        return None;
    }
    (spec.is_empty() || (def.spec && specifier(spec))).then_some(def)
}

/// `v`, `a`, `v:N`, `a:N` or `N`, N under 10.
fn specifier(spec: &str) -> bool {
    let tail = |s: &str| s.len() == 1 && s.bytes().all(|b| b.is_ascii_digit());
    match spec.split_once(':') {
        Some(("v" | "a", n)) => tail(n),
        Some(_) => false,
        None => matches!(spec, "v" | "a") || tail(spec),
    }
}

/// Why an option the table lacks is not there.
pub(super) fn refusal(argument: &str) -> Option<&'static str> {
    let base = argument.strip_prefix('-')?.split(':').next()?;
    REFUSED.iter().find(|(name, _)| *name == base).map(|(_, why)| *why)
}

/// A codec name: lowercase letters, digits, `_` and `-`, 2 to 32 characters.
pub(super) fn codec_name(name: &str) -> bool {
    (2..=32).contains(&name.len())
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
        && name.bytes().next().is_some_and(|b| b.is_ascii_lowercase())
}

/// A name of `[A-Za-z0-9_]{1,24}`.
pub(super) fn plain_name(name: &str) -> bool {
    (1..=24).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}
