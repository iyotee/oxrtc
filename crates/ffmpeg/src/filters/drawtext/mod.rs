//! `#drawtext=`: the text a source asks FFmpeg to draw on its picture, built
//! from checked parts instead of pasted into the filter graph (F16 FFHW2).
//!
//! go2rtc hands the value to FFmpeg verbatim as `drawtext=<value>`, so a
//! value can read a file of the machine (`textfile=`, measured: it draws
//! `C:/Windows/win.ini` onto the picture), name any font file, reload a file
//! on every frame, or end the filter with a comma and start another
//! (`movie=`, `subtitles=`). [`DrawText::parse`] reads the value as FFmpeg
//! would (both levels of its escaping), keeps only the options of a table
//! with the type each value must have, and writes one `drawtext=` string back
//! with every value escaped, a font file of the configured list always
//! given, and go2rtc's timestamp as the text when there is none.
//!
//! A value that is the name of a template of the configuration file is the
//! operator's own text and is not read here (D6): the caller looks the name up
//! first, as go2rtc's `configTemplate` does.

mod color;
mod escape;
mod expr;
mod fonts;
mod keys;
mod text;

#[cfg(any(test, feature = "fuzzing"))]
pub(crate) mod fuzz;
#[cfg(test)]
mod fuzz_tests;
#[cfg(test)]
mod real_tests;

use std::fmt;

use thiserror::Error;

pub use color::ColorError;
pub use escape::SyntaxError;
pub use expr::ExprError;
pub use fonts::FontSet;
pub use text::TextError;

use keys::Kind;

/// Longest value, in bytes, a source may give.
pub const MAX_BYTES: usize = 1024;

/// Most options in one value.
const MAX_OPTIONS: usize = 24;

/// Why a value is not drawn.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DrawTextError {
    /// More than [`MAX_BYTES`].
    #[error("the drawtext value is longer than 1024 bytes")]
    TooLong,
    /// A control character anywhere.
    #[error("the drawtext value holds a control character")]
    Control,
    /// Not options of one filter, as FFmpeg reads them.
    #[error("the drawtext value is not a list of name=value options: {0}")]
    Syntax(#[from] SyntaxError),
    /// More options than [`MAX_OPTIONS`] (24).
    #[error("the drawtext value has more than 24 options")]
    TooMany,
    /// An option given twice.
    #[error("drawtext option {0:?} is given twice")]
    Duplicate(String),
    /// An option that exists in FFmpeg and is not offered.
    #[error("drawtext option {0:?} is refused: {1}")]
    Refused(String, &'static str),
    /// An option that does not exist.
    #[error("drawtext has no option {0:?} here; offered: {offered}", offered = offered())]
    Unknown(String),
    /// An option with a value it cannot have.
    #[error("drawtext option {0:?}: {1}")]
    Value(String, String),
    /// The text.
    #[error("drawtext option \"text\": {0}")]
    Text(#[from] TextError),
    /// No font: the list is empty and fontconfig is not allowed.
    #[error("no font file is configured for drawtext (ffmpeg.fontfiles)")]
    NoFont,
    /// A font that is not in the list.
    #[error("drawtext font {0:?} is not one of the configured fonts: {1}")]
    FontNotListed(String, String),
}

/// The option names for a message.
fn offered() -> String {
    keys::KEYS.iter().map(|(name, _)| *name).collect::<Vec<_>>().join(", ")
}

/// A checked `drawtext` filter: options of the table with canonical values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrawText {
    /// Name and decoded value of each option, the font first.
    options: Vec<(&'static str, String)>,
}

impl DrawText {
    /// Reads a source's `#drawtext=` value.
    ///
    /// # Errors
    ///
    /// The first thing wrong with the value: syntax FFmpeg would read as
    /// another filter, an option outside the table, a value outside its type,
    /// a font outside the list, an expansion in the text that is not allowed.
    pub fn parse(value: &str, fonts: &FontSet) -> Result<Self, DrawTextError> {
        if value.len() > MAX_BYTES {
            return Err(DrawTextError::TooLong);
        }
        if value.chars().any(char::is_control) {
            return Err(DrawTextError::Control);
        }
        let pairs = escape::decode_options(value)?;
        if pairs.len() > MAX_OPTIONS {
            return Err(DrawTextError::TooMany);
        }
        let mut options: Vec<(&'static str, String)> = Vec::new();
        let (mut text, mut file, mut family, mut literal) = (None, None, None, false);
        let mut seen: Vec<&'static str> = Vec::new();
        for (name, raw) in pairs {
            let Some(&(key, kind)) = keys::KEYS.iter().find(|(key, _)| *key == name) else {
                return Err(match keys::refused(&name) {
                    Some(why) => DrawTextError::Refused(name, why),
                    None => DrawTextError::Unknown(name.chars().take(32).collect()),
                });
            };
            if seen.contains(&key) {
                return Err(DrawTextError::Duplicate(name));
            }
            seen.push(key);
            match kind {
                Kind::Text => text = Some(raw),
                Kind::FontFile => file = Some(raw),
                Kind::Family => family = Some(raw),
                kind => {
                    let canonical = keys::canonical(kind, &raw).map_err(|why| DrawTextError::Value(name, why))?;
                    literal |= key == "expansion" && canonical == "none";
                    options.push((key, canonical));
                }
            }
        }
        let text = match text {
            Some(raw) if literal => text::literal(&raw)?,
            Some(raw) => text::canonical(&raw)?,
            None if literal => return Err(TextError::Empty.into()),
            None => text::DEFAULT.to_owned(),
        };
        options.push(("text", text));
        options.insert(0, font(fonts, file, family)?);
        Ok(Self { options })
    }

    /// The option `name`, as FFmpeg will receive it (before escaping).
    #[must_use]
    pub fn option(&self, name: &str) -> Option<&str> {
        self.options.iter().find(|(key, _)| *key == name).map(|(_, value)| value.as_str())
    }

    /// The options in the order they are written, as `(name, value)`.
    pub fn options(&self) -> impl Iterator<Item = (&str, &str)> {
        self.options.iter().map(|(key, value)| (*key, value.as_str()))
    }

    /// The filter as one string for a filtergraph: `drawtext=name=value:...`,
    /// each value escaped for both levels, so that no `,` `;` `[` `]` ends it
    /// and no value reads as another option.
    #[must_use]
    pub fn filter(&self) -> String {
        let options: Vec<String> =
            self.options.iter().map(|(key, value)| format!("{key}={}", escape::option_value(value))).collect();
        format!("drawtext={}", escape::graph_text(&options.join(":")))
    }
}

impl fmt::Display for DrawText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.filter())
    }
}

/// The option that gives FFmpeg its font: `fontfile` of the list always, `font`
/// (a family fontconfig finds) only when the set allows fontconfig and no
/// listed file has that name.
fn font(
    fonts: &FontSet,
    file: Option<String>,
    family: Option<String>,
) -> Result<(&'static str, String), DrawTextError> {
    let listed = || fonts.names().join(", ");
    if let Some(name) = file {
        if name.len() > 260 {
            return Err(DrawTextError::FontNotListed(name.chars().take(32).collect(), listed()));
        }
        return match fonts.file(&name) {
            Some(path) => Ok(("fontfile", FontSet::argument(path))),
            None => Err(DrawTextError::FontNotListed(name, listed())),
        };
    }
    if let Some(name) = family {
        let valid = (1..=64).contains(&name.len())
            && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '-'));
        if !valid {
            return Err(DrawTextError::Value(
                "font".into(),
                "a family name is 1 to 64 letters, digits, spaces, _ or -".into(),
            ));
        }
        if let Some(path) = fonts.family(&name) {
            return Ok(("fontfile", FontSet::argument(path)));
        }
        if fonts.fontconfig() {
            return Ok(("font", name));
        }
        return Err(DrawTextError::FontNotListed(name, listed()));
    }
    match fonts.default_file() {
        Some(path) => Ok(("fontfile", FontSet::argument(path))),
        None if fonts.fontconfig() => Ok(("font", "Sans".into())),
        None => Err(DrawTextError::NoFont),
    }
}

#[cfg(test)]
#[path = "mod_tests.rs"]
mod tests;
