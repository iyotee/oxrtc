//! The filter chains of `-vf` and `-af`: a list of filters of an allow list,
//! each with options typed one by one. Nothing that reads a file or opens a
//! connection (`movie`, `subtitles`, `sendcmd`, a LUT file, a `file=` option)
//! is in the list, and `drawtext` is read by the checked builder of F16's
//! FFHW2, never by this table.

use super::{expr, time};
use crate::filters::drawtext::{DrawText, FontSet};

/// Filters in one chain.
const MAX_FILTERS: usize = 8;
/// Bytes in one filter that is not `drawtext`.
const MAX_BYTES: usize = 120;

/// The kind of media a chain filters.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Media {
    Video,
    Audio,
}

/// What an option of a filter takes.
#[derive(Clone, Copy)]
enum Arg {
    Int(i64, i64),
    Num(f64, f64),
    Expr,
    Word(&'static [&'static str]),
    /// Names joined by `|` (`yuv420p|nv12`).
    Names,
    /// Whole numbers joined by `|` (`8000|16000`).
    Numbers,
    /// A number, or a number and `dB`.
    Volume,
    Rate,
}

struct Filter {
    name: &'static str,
    media: Media,
    /// Options in positional order, then the keyed-only ones; `positional` of
    /// them (from the first) may be given without their name.
    options: &'static [(&'static str, Arg)],
    positional: usize,
}

use Arg::{Expr, Int, Names, Num, Numbers, Rate, Volume, Word};
use Media::{Audio, Video};

const SECONDS: Arg = Num(0.0, time::MAX_SECONDS);
const BOOL: &[&str] = &["0", "1", "true", "false"];
const SCALE_FLAGS: &[&str] =
    &["fast_bilinear", "bilinear", "bicubic", "neighbor", "area", "bicublin", "gauss", "sinc", "lanczos", "spline"];

static FILTERS: &[Filter] = &[
    Filter {
        name: "scale",
        media: Video,
        options: &[
            ("w", Expr),
            ("h", Expr),
            ("flags", Word(SCALE_FLAGS)),
            ("force_original_aspect_ratio", Word(&["disable", "decrease", "increase", "0", "1", "2"])),
            ("force_divisible_by", Int(1, 64)),
            ("width", Expr),
            ("height", Expr),
        ],
        positional: 2,
    },
    Filter {
        name: "transpose",
        media: Video,
        options: &[
            ("dir", Word(&["0", "1", "2", "3", "cclock_flip", "clock", "cclock", "clock_flip"])),
            ("passthrough", Word(&["none", "portrait", "landscape"])),
        ],
        positional: 1,
    },
    Filter { name: "hflip", media: Video, options: &[], positional: 0 },
    Filter { name: "vflip", media: Video, options: &[], positional: 0 },
    Filter { name: "null", media: Video, options: &[], positional: 0 },
    Filter { name: "anull", media: Audio, options: &[], positional: 0 },
    Filter {
        name: "fps",
        media: Video,
        options: &[("fps", Rate), ("round", Word(&["zero", "inf", "down", "up", "near"]))],
        positional: 1,
    },
    Filter {
        name: "crop",
        media: Video,
        options: &[
            ("w", Expr),
            ("h", Expr),
            ("x", Expr),
            ("y", Expr),
            ("out_w", Expr),
            ("out_h", Expr),
            ("keep_aspect", Word(BOOL)),
            ("exact", Word(BOOL)),
        ],
        positional: 4,
    },
    Filter { name: "format", media: Video, options: &[("pix_fmts", Names)], positional: 1 },
    Filter { name: "setpts", media: Video, options: &[("expr", Expr)], positional: 1 },
    Filter { name: "asetpts", media: Audio, options: &[("expr", Expr)], positional: 1 },
    Filter { name: "setsar", media: Video, options: &[("sar", Expr)], positional: 1 },
    Filter { name: "setdar", media: Video, options: &[("dar", Expr)], positional: 1 },
    Filter {
        name: "eq",
        media: Video,
        options: &[
            ("contrast", Num(-1000.0, 1000.0)),
            ("brightness", Num(-1.0, 1.0)),
            ("saturation", Num(0.0, 3.0)),
            ("gamma", Num(0.1, 10.0)),
            ("gamma_r", Num(0.1, 10.0)),
            ("gamma_g", Num(0.1, 10.0)),
            ("gamma_b", Num(0.1, 10.0)),
            ("gamma_weight", Num(0.0, 1.0)),
        ],
        positional: 8,
    },
    Filter {
        name: "hue",
        media: Video,
        options: &[
            ("h", Num(-3600.0, 3600.0)),
            ("s", Num(-10.0, 10.0)),
            ("H", Num(-63.0, 63.0)),
            ("b", Num(-10.0, 10.0)),
        ],
        positional: 2,
    },
    Filter {
        name: "unsharp",
        media: Video,
        options: &[
            ("luma_msize_x", Int(3, 23)),
            ("luma_msize_y", Int(3, 23)),
            ("luma_amount", Num(-2.0, 5.0)),
            ("chroma_msize_x", Int(3, 23)),
            ("chroma_msize_y", Int(3, 23)),
            ("chroma_amount", Num(-2.0, 5.0)),
        ],
        positional: 6,
    },
    Filter {
        name: "yadif",
        media: Video,
        options: &[
            (
                "mode",
                Word(&["0", "1", "2", "3", "send_frame", "send_field", "send_frame_nospatial", "send_field_nospatial"]),
            ),
            ("parity", Word(&["0", "1", "-1", "tff", "bff", "auto"])),
            ("deint", Word(&["0", "1", "all", "interlaced"])),
        ],
        positional: 3,
    },
    Filter {
        name: "trim",
        media: Video,
        options: &[
            ("start", SECONDS),
            ("end", SECONDS),
            ("duration", SECONDS),
            ("start_frame", Int(0, 100_000_000)),
            ("end_frame", Int(0, 100_000_000)),
        ],
        positional: 0,
    },
    Filter {
        name: "atrim",
        media: Audio,
        options: &[
            ("start", SECONDS),
            ("end", SECONDS),
            ("duration", SECONDS),
            ("start_sample", Int(0, 1_000_000_000_000)),
            ("end_sample", Int(0, 1_000_000_000_000)),
        ],
        positional: 0,
    },
    Filter { name: "atempo", media: Audio, options: &[("tempo", Num(0.5, 100.0))], positional: 1 },
    Filter {
        name: "volume",
        media: Audio,
        options: &[("volume", Volume), ("precision", Word(&["fixed", "float", "double"]))],
        positional: 1,
    },
    Filter {
        name: "aresample",
        media: Audio,
        options: &[("sample_rate", Int(4000, 192_000)), ("async", Int(0, 1000)), ("first_pts", Int(0, 1_000_000_000))],
        positional: 1,
    },
    Filter { name: "highpass", media: Audio, options: &PASS, positional: 1 },
    Filter { name: "lowpass", media: Audio, options: &PASS, positional: 1 },
    Filter {
        name: "aformat",
        media: Audio,
        options: &[("sample_fmts", Names), ("sample_rates", Numbers), ("channel_layouts", Names)],
        positional: 3,
    },
];

const PASS: [(&str, Arg); 5] = [
    ("frequency", Num(1.0, 192_000.0)),
    ("poles", Int(1, 2)),
    ("width_type", Word(&["h", "q", "o", "s", "k"])),
    ("width", Num(0.01, 100_000.0)),
    ("mix", Num(0.0, 1.0)),
];

/// Reads a chain, returning it as it goes to FFmpeg.
pub(super) fn chain(text: &str, media: Media, fonts: Option<&FontSet>) -> Result<String, String> {
    if text.is_empty() {
        return Err("the filter chain is empty".into());
    }
    let elements = split(text)?;
    if elements.len() > MAX_FILTERS {
        return Err(format!("a chain has at most {MAX_FILTERS} filters"));
    }
    let mut out = Vec::new();
    for element in elements {
        let (name, args) = element.split_once('=').map_or((element.as_str(), None), |(n, a)| (n, Some(a)));
        if name == "drawtext" && media == Video {
            let fonts = fonts.ok_or("drawtext needs a configured font (ffmpeg.fontfiles)")?;
            let drawn = DrawText::parse(args.unwrap_or_default(), fonts).map_err(|e| e.to_string())?;
            out.push(drawn.filter());
            continue;
        }
        if element.len() > MAX_BYTES {
            return Err(format!("a filter without drawtext is at most {MAX_BYTES} bytes"));
        }
        out.push(plain(name, args, media)?);
    }
    Ok(out.join(","))
}

/// The filters of `text`, split at the commas that FFmpeg's graph parser
/// would read as the end of a filter: those outside a backslash escape and a
/// pair of single quotes.
fn split(text: &str) -> Result<Vec<String>, String> {
    let (mut parts, mut current) = (Vec::new(), String::new());
    let (mut quoted, mut escaped) = (false, false);
    for c in text.chars() {
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == '\'' {
            quoted = !quoted;
        } else if c == ',' && !quoted {
            parts.push(std::mem::take(&mut current));
            continue;
        }
        current.push(c);
    }
    if quoted || escaped {
        return Err("a quote or a backslash is not closed".into());
    }
    parts.push(current);
    if parts.iter().any(String::is_empty) {
        return Err("a filter of the chain is empty".into());
    }
    Ok(parts)
}

fn plain(name: &str, args: Option<&str>, media: Media) -> Result<String, String> {
    if name == "pan" && media == Audio {
        return pan(args).map(|a| format!("pan={a}"));
    }
    let Some(filter) = FILTERS.iter().find(|f| f.name == name && f.media == media) else {
        return Err(refused_filter(name, media));
    };
    let Some(args) = args else { return Ok(name.to_owned()) };
    if args.is_empty() {
        return Err(format!("{name}= has no options"));
    }
    if let Some(bad) = args.chars().find(|c| !(c.is_ascii_graphic() && !"\\'\"[];,".contains(*c))) {
        return Err(format!("{name}: the character {bad:?} is not accepted in an option"));
    }
    let (mut position, mut keyed, mut seen) = (0, false, Vec::new());
    for part in args.split(':') {
        let (key, value) = match part.split_once('=') {
            Some((k, v)) => {
                keyed = true;
                (k, v)
            }
            None if keyed => return Err(format!("{name}: a value without its name comes before the named ones")),
            None => {
                let (key, _) = filter
                    .options
                    .get(position)
                    .filter(|_| position < filter.positional)
                    .ok_or_else(|| format!("{name} takes {} option(s) without a name", filter.positional))?;
                position += 1;
                (*key, part)
            }
        };
        let Some((_, arg)) = filter.options.iter().find(|(k, _)| *k == key) else {
            return Err(format!("{name} has no option {key:?} here"));
        };
        if seen.contains(&key) {
            return Err(format!("{name}: option {key:?} is given twice"));
        }
        seen.push(key);
        value_of(*arg, value).map_err(|why| format!("{name}: option {key:?}: {why}"))?;
    }
    Ok(format!("{name}={args}"))
}

fn value_of(arg: Arg, value: &str) -> Result<(), &'static str> {
    match arg {
        Arg::Int(min, max) => time::int(value, min, max).map(|_| ()),
        Arg::Num(min, max) => time::float(value, min, max).map(|_| ()),
        Arg::Expr => expr::check(value),
        Arg::Word(list) if list.contains(&value) => Ok(()),
        Arg::Word(_) => Err("not one of the values offered"),
        Arg::Names => each(value, |n| {
            (1..=24).contains(&n.len())
                && n.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'.')
        }),
        Arg::Numbers => each(value, |n| time::int(n, 4000, 192_000).is_ok()),
        Arg::Volume => match value.strip_suffix("dB") {
            Some(decibels) => time::float(decibels, -100.0, 100.0).map(|_| ()),
            None => time::float(value, 0.0, 100.0).map(|_| ()),
        },
        Arg::Rate => time::rate(value),
    }
}

/// `a|b|c`, 1 to 8 names, each accepted by `ok`.
fn each(value: &str, ok: impl Fn(&str) -> bool) -> Result<(), &'static str> {
    let names: Vec<&str> = value.split('|').collect();
    if names.len() > 8 || !names.iter().all(|n| ok(n)) {
        return Err("expected up to 8 names joined by |");
    }
    Ok(())
}

/// `pan=stereo|c0=c0|c1=0.5*c0+0.5*c1`.
fn pan(args: Option<&str>) -> Result<String, String> {
    let args = args.ok_or("pan needs a layout and its channels")?;
    let mut parts = args.split('|');
    let layout = parts.next().unwrap_or_default();
    if !(1..=16).contains(&layout.len())
        || !layout.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.')
    {
        return Err("pan: the layout is a name such as mono, stereo or 5.1".into());
    }
    let mut count = 0;
    for part in parts {
        let (channel, formula) = part.split_once('=').ok_or("pan: a channel is cN=formula")?;
        let numbered = channel.strip_prefix('c').is_some_and(|n| n.len() == 1 && n.bytes().all(|b| b.is_ascii_digit()));
        if !numbered {
            return Err("pan: a channel is c0 to c9".into());
        }
        expr::check(formula).map_err(|why| format!("pan: {why}"))?;
        count += 1;
        if count > 8 {
            return Err("pan: at most 8 channels".into());
        }
    }
    if count == 0 {
        return Err("pan needs at least one channel".into());
    }
    Ok(args.to_owned())
}

/// The sentence for a filter that is not in the list.
fn refused_filter(name: &str, media: Media) -> String {
    const FOR_GOOD: [&str; 12] = [
        "movie",
        "amovie",
        "subtitles",
        "ass",
        "sendcmd",
        "asendcmd",
        "lut3d",
        "haldclut",
        "zmq",
        "azmq",
        "curves",
        "geq",
    ];
    if FOR_GOOD.contains(&name) {
        return format!("the filter {name:?} can read a file or open a connection and is refused");
    }
    let kind = if media == Video { "video" } else { "audio" };
    let offered: Vec<&str> = FILTERS.iter().filter(|f| f.media == media).map(|f| f.name).collect();
    let extra = if media == Video { ", drawtext" } else { ", pan" };
    format!("the {kind} filter {name:?} is not offered; offered: {}{extra}", offered.join(", "))
}
