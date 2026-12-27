//! The options of `drawtext` a source may set, each with the type its value
//! must have, and the ones that are refused with the reason.

use super::{color, expr};

/// What an option's value is.
#[derive(Clone, Copy)]
pub(super) enum Kind {
    /// The text: read by [`super::text`].
    Text,
    /// An expression over these names.
    Expr(&'static [&'static str]),
    /// A whole number between these two.
    Int(i32, i32),
    /// One to four whole numbers from 0 to 512 separated by `|`.
    Border,
    /// A colour.
    Color,
    /// `0` or `1`.
    Bool,
    /// Alignment flags.
    Align,
    /// One of these words.
    Word(&'static [&'static str]),
    /// A font file of the list, by name.
    FontFile,
    /// A font family.
    Family,
}

/// The names `x`, `y` and `alpha` may use: the position ones of FFmpeg's list.
pub(super) const POSITION: &[&str] = &[
    "w",
    "h",
    "W",
    "H",
    "main_w",
    "main_h",
    "text_w",
    "text_h",
    "tw",
    "th",
    "line_h",
    "lh",
    "t",
    "n",
    "ascent",
    "descent",
    "max_glyph_a",
    "max_glyph_d",
    "max_glyph_h",
    "max_glyph_w",
    "sar",
    "dar",
    "hsub",
    "vsub",
];

/// The names a fade may use.
pub(super) const TIME: &[&str] = &["t", "n"];

/// The flags of `text_align`.
const ALIGN: [&str; 12] = ["left", "L", "right", "R", "center", "C", "top", "T", "bottom", "B", "middle", "M"];

/// The options a source may set, in no order.
pub(super) const KEYS: [(&str, Kind); 24] = [
    ("text", Kind::Text),
    ("x", Kind::Expr(POSITION)),
    ("y", Kind::Expr(POSITION)),
    ("fontsize", Kind::Int(6, 512)),
    ("fontcolor", Kind::Color),
    ("boxcolor", Kind::Color),
    ("bordercolor", Kind::Color),
    ("shadowcolor", Kind::Color),
    ("box", Kind::Bool),
    ("boxborderw", Kind::Border),
    ("boxw", Kind::Int(0, 8192)),
    ("boxh", Kind::Int(0, 8192)),
    ("borderw", Kind::Int(-64, 64)),
    ("shadowx", Kind::Int(-64, 64)),
    ("shadowy", Kind::Int(-64, 64)),
    ("line_spacing", Kind::Int(-256, 256)),
    ("tabsize", Kind::Int(0, 64)),
    ("alpha", Kind::Expr(TIME)),
    ("text_align", Kind::Align),
    ("y_align", Kind::Word(&["text", "baseline", "font"])),
    ("text_shaping", Kind::Bool),
    ("expansion", Kind::Word(&["normal", "none"])),
    ("fontfile", Kind::FontFile),
    ("font", Kind::Family),
];

/// The options of FFmpeg's `drawtext` that are refused, and why.
pub(super) const REFUSED: [(&str, &str); 14] = [
    ("textfile", "it reads a file of the machine onto the picture"),
    ("text_source", "it reads a source of text from outside the picture"),
    ("reload", "it reads a file of the machine again and again"),
    ("fontcolor_expr", "its expansions are not limited"),
    ("timecode", "it is not offered"),
    ("timecode_rate", "it is not offered"),
    ("tc24hmax", "it is not offered"),
    ("basetime", "it is not offered"),
    ("enable", "it is not offered"),
    ("ft_load_flags", "it is not offered"),
    ("fix_bounds", "it is not offered"),
    ("start_number", "it is not offered"),
    ("r", "it is not offered"),
    ("rate", "it is not offered"),
];

/// The option `name` of the table (the fuzz harness and the tests read it; the builder walks the table itself).
#[cfg(any(test, feature = "fuzzing"))]
pub(super) fn find(name: &str) -> Option<Kind> {
    KEYS.iter().find(|(key, _)| *key == name).map(|(_, kind)| *kind)
}

/// The reason option `name` is refused, if it is.
pub(super) fn refused(name: &str) -> Option<&'static str> {
    REFUSED.iter().find(|(key, _)| *key == name).map(|(_, why)| *why)
}

fn int(raw: &str, least: i32, most: i32) -> Result<i32, String> {
    let digits = raw.strip_prefix('-').unwrap_or(raw);
    if digits.is_empty() || digits.len() > 6 || !digits.chars().all(|c| c.is_ascii_digit()) {
        return Err(format!("{raw:?} is not a whole number"));
    }
    let value: i32 = raw.parse().map_err(|_| format!("{raw:?} is not a whole number"))?;
    if value < least || value > most {
        return Err(format!("{value} is outside {least} to {most}"));
    }
    Ok(value)
}

/// `raw`, the decoded value of an option of `kind` other than the text and the
/// fonts, written canonically.
///
/// # Errors
///
/// Why it is not a value of the kind.
pub(super) fn canonical(kind: Kind, raw: &str) -> Result<String, String> {
    match kind {
        Kind::Expr(names) => expr::canonical(raw, names).map_err(|e| e.to_string()),
        Kind::Int(least, most) => int(raw, least, most).map(|n| n.to_string()),
        Kind::Border => {
            let parts: Vec<&str> = raw.split('|').collect();
            if parts.len() > 4 {
                return Err("at most four widths".into());
            }
            let widths: Result<Vec<String>, String> =
                parts.iter().map(|p| int(p, 0, 512).map(|n| n.to_string())).collect();
            widths.map(|w| w.join("|"))
        }
        Kind::Color => color::canonical(raw).map_err(|e| e.to_string()),
        Kind::Bool => match raw {
            "1" | "true" => Ok("1".into()),
            "0" | "false" => Ok("0".into()),
            _ => Err(format!("{raw:?} is not 0 or 1")),
        },
        Kind::Align => {
            let flags: Vec<&str> = raw.split(['+', '|']).collect();
            match flags.iter().find(|f| !ALIGN.contains(f)) {
                Some(bad) => Err(format!("{bad:?} is not one of {}", ALIGN.join(", "))),
                None => Ok(flags.join("+")),
            }
        }
        Kind::Word(words) => {
            if words.contains(&raw) {
                Ok(raw.to_owned())
            } else {
                Err(format!("{raw:?} is not one of {}", words.join(", ")))
            }
        }
        Kind::Text | Kind::FontFile | Kind::Family => Err("not a plain value".into()),
    }
}

#[cfg(test)]
#[path = "keys_tests.rs"]
mod tests;
