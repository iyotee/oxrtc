//! Colours as `drawtext` reads them: a name of FFmpeg's table, `#RRGGBB` or
//! `#RRGGBBAA` (also written `0x...`), each with an optional `@alpha` of 0
//! to 1. `random` and anything else FFmpeg parses is refused.

use thiserror::Error;

/// The names FFmpeg 8.0.1's colour table has (the CSS list less `darkgrey`,
/// `darkslategrey`, `dimgrey`, `grey`, `lightgray`, `lightslategrey`, `rebeccapurple` and
/// `slategrey`, which it does not know: every name was run through it), lower case.
pub(super) const NAMES: [&str; 140] = [
    "aliceblue",
    "antiquewhite",
    "aqua",
    "aquamarine",
    "azure",
    "beige",
    "bisque",
    "black",
    "blanchedalmond",
    "blue",
    "blueviolet",
    "brown",
    "burlywood",
    "cadetblue",
    "chartreuse",
    "chocolate",
    "coral",
    "cornflowerblue",
    "cornsilk",
    "crimson",
    "cyan",
    "darkblue",
    "darkcyan",
    "darkgoldenrod",
    "darkgray",
    "darkgreen",
    "darkkhaki",
    "darkmagenta",
    "darkolivegreen",
    "darkorange",
    "darkorchid",
    "darkred",
    "darksalmon",
    "darkseagreen",
    "darkslateblue",
    "darkslategray",
    "darkturquoise",
    "darkviolet",
    "deeppink",
    "deepskyblue",
    "dimgray",
    "dodgerblue",
    "firebrick",
    "floralwhite",
    "forestgreen",
    "fuchsia",
    "gainsboro",
    "ghostwhite",
    "gold",
    "goldenrod",
    "gray",
    "green",
    "greenyellow",
    "honeydew",
    "hotpink",
    "indianred",
    "indigo",
    "ivory",
    "khaki",
    "lavender",
    "lavenderblush",
    "lawngreen",
    "lemonchiffon",
    "lightblue",
    "lightcoral",
    "lightcyan",
    "lightgoldenrodyellow",
    "lightgreen",
    "lightgrey",
    "lightpink",
    "lightsalmon",
    "lightseagreen",
    "lightskyblue",
    "lightslategray",
    "lightsteelblue",
    "lightyellow",
    "lime",
    "limegreen",
    "linen",
    "magenta",
    "maroon",
    "mediumaquamarine",
    "mediumblue",
    "mediumorchid",
    "mediumpurple",
    "mediumseagreen",
    "mediumslateblue",
    "mediumspringgreen",
    "mediumturquoise",
    "mediumvioletred",
    "midnightblue",
    "mintcream",
    "mistyrose",
    "moccasin",
    "navajowhite",
    "navy",
    "oldlace",
    "olive",
    "olivedrab",
    "orange",
    "orangered",
    "orchid",
    "palegoldenrod",
    "palegreen",
    "paleturquoise",
    "palevioletred",
    "papayawhip",
    "peachpuff",
    "peru",
    "pink",
    "plum",
    "powderblue",
    "purple",
    "red",
    "rosybrown",
    "royalblue",
    "saddlebrown",
    "salmon",
    "sandybrown",
    "seagreen",
    "seashell",
    "sienna",
    "silver",
    "skyblue",
    "slateblue",
    "slategray",
    "snow",
    "springgreen",
    "steelblue",
    "tan",
    "teal",
    "thistle",
    "tomato",
    "turquoise",
    "violet",
    "wheat",
    "white",
    "whitesmoke",
    "yellow",
    "yellowgreen",
];

/// Why a text is not a colour.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ColorError {
    /// Not a name of the table.
    #[error("unknown colour name {0:?}")]
    Name(String),
    /// A `#` or `0x` form that is not six or eight hex digits.
    #[error("a colour in hex is #RRGGBB or #RRGGBBAA")]
    Hex,
    /// An `@alpha` that is not a number from 0 to 1.
    #[error("the alpha after @ is a number from 0 to 1")]
    Alpha,
}

/// `text` as a colour, written canonically.
///
/// # Errors
///
/// What is wrong with it.
pub(super) fn canonical(text: &str) -> Result<String, ColorError> {
    let (color, alpha) = match text.split_once('@') {
        Some((color, alpha)) => (color, Some(alpha)),
        None => (text, None),
    };
    let mut out = if let Some(hex) = color.strip_prefix('#').or_else(|| color.strip_prefix("0x")) {
        if !matches!(hex.len(), 6 | 8) || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(ColorError::Hex);
        }
        format!("#{}", hex.to_ascii_lowercase())
    } else {
        let name = color.to_ascii_lowercase();
        if !NAMES.contains(&name.as_str()) {
            return Err(ColorError::Name(color.chars().take(24).collect()));
        }
        name
    };
    if let Some(alpha) = alpha {
        out.push('@');
        out.push_str(&unit(alpha)?);
    }
    Ok(out)
}

/// A decimal from 0 to 1 with at most four decimals, as `0`, `1`, `.5` or `0.25`.
pub(super) fn unit(text: &str) -> Result<String, ColorError> {
    let (whole, fraction) = text.split_once('.').map_or((text, ""), |(w, f)| (w, f));
    let digits = |s: &str| s.chars().all(|c| c.is_ascii_digit());
    if !digits(whole) || !digits(fraction) || fraction.len() > 4 || (whole.is_empty() && fraction.is_empty()) {
        return Err(ColorError::Alpha);
    }
    let value: f64 = format!("{}.{}0", if whole.is_empty() { "0" } else { whole }, fraction)
        .parse()
        .map_err(|_| ColorError::Alpha)?;
    if value > 1.0 {
        return Err(ColorError::Alpha);
    }
    Ok(text.to_owned())
}

#[cfg(test)]
#[path = "color_tests.rs"]
mod tests;
