//! The checked grammar of inline `#raw=` and `#input=` arguments (F16 FFRAW1).
//!
//! go2rtc splits what follows `#raw=` or `#input=` by shell rules and runs it,
//! so any option, a second `-i`, an output file or a `movie=` filter runs. A
//! template named in the file stays the operator's free text (D6); what a
//! *source* writes inline is read here against a table: the words are split as
//! go2rtc splits them ([`crate::split::quote_split`]), then each token must be
//! an option of the table followed by a value of its kind, and filter chains
//! are read filter by filter. What is accepted is the same harmless thing
//! go2rtc would run; the rest is refused with the first token named.
//!
//! The checker only reads: what it returns is the argument vector to insert,
//! where [`Checker::raw`] and [`Checker::input`] each have their place in the
//! plan (`args.rs`).

use std::collections::BTreeSet;

use thiserror::Error;

use crate::filters::drawtext::FontSet;
use crate::split::{SplitError, quote_split};

mod expr;
mod filter;
mod params;
mod table;
mod time;

#[cfg(any(test, feature = "fuzzing"))]
pub(crate) mod fuzz;

use filter::Media;
use table::{Def, Kind, Scope};

/// Most bytes of inline text.
pub const MAX_BYTES: usize = 1024;
/// Most tokens.
pub const MAX_TOKENS: usize = 64;
/// Most bytes in one token.
pub const MAX_TOKEN: usize = 120;
/// What stands where the input's URL goes.
pub const INPUT: &str = "{input}";
/// What stands where `#timeout=` goes, in microseconds.
pub const TIMEOUT: &str = "{timeout}";

/// Why inline arguments are refused, naming the first thing wrong.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RawError {
    /// Too long, too many tokens or a control character.
    #[error("inline arguments are {0}")]
    Size(&'static str),
    /// Not splittable (a quote not closed).
    #[error("inline arguments cannot be split: {0}")]
    Split(#[from] SplitError),
    /// An option that exists in FFmpeg and is refused for good.
    #[error("option {token} is refused: {why}")]
    Refused {
        /// The token, shortened and without URL credentials.
        token: String,
        /// Why.
        why: &'static str,
    },
    /// An option that is not in the table.
    #[error(
        "{token} is not an option inline arguments offer; name a template of the ffmpeg: section for anything else"
    )]
    Unknown {
        /// The token.
        token: String,
    },
    /// A value where an option stands.
    #[error("{token} is not an option: inline arguments are options with their values")]
    NotAnOption {
        /// The token.
        token: String,
    },
    /// An option of the other side (`-f` in `#raw=`, `-to` in `#input=`).
    #[error("option {token} is not accepted in {place}")]
    WrongPlace {
        /// The token.
        token: String,
        /// `#raw=` or `#input=`.
        place: &'static str,
    },
    /// An option without its value.
    #[error("option {token} needs a value")]
    NeedsValue {
        /// The token.
        token: String,
    },
    /// A value that is not of the option's kind.
    #[error("option {option} cannot take {value}: {why}")]
    Value {
        /// The option.
        option: String,
        /// The value, shortened.
        value: String,
        /// What is wrong.
        why: String,
    },
    /// The same option twice.
    #[error("option {token} is given twice")]
    Duplicate {
        /// The token.
        token: String,
    },
    /// `{input}` missing, twice or not after `-i`.
    #[error("an input template holds -i {{input}} once, after its options: {0}")]
    Input(&'static str),
}

/// What a checker knows of the machine: which codecs this FFmpeg has (all
/// names of the right shape until the capability probe tells), and the fonts
/// `drawtext` may use.
#[derive(Debug, Clone, Default)]
pub struct Checker {
    codecs: Option<BTreeSet<String>>,
    fonts: Option<FontSet>,
}

impl Checker {
    /// A checker that takes any codec name of the right shape and refuses
    /// `drawtext` (no font is configured).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The encoders (and `copy`) this FFmpeg has: a codec name outside the
    /// list is refused with the list's size in the sentence.
    #[must_use]
    #[cfg_attr(not(test), allow(dead_code))] // FFIN2's probe fills it
    pub fn with_codecs(mut self, names: impl IntoIterator<Item = String>) -> Self {
        self.codecs = Some(names.into_iter().collect());
        self
    }

    /// The fonts `drawtext` of a `-vf` chain may use.
    #[must_use]
    #[cfg_attr(not(test), allow(dead_code))] // FFHW5 gives the configured fonts
    pub fn with_fonts(mut self, fonts: FontSet) -> Self {
        self.fonts = Some(fonts);
        self
    }

    /// The arguments of `#raw=<text>`, as they go on the command line.
    ///
    /// # Errors
    ///
    /// The first token that is not of the table, naming it.
    pub fn raw(&self, text: &str) -> Result<Vec<String>, RawError> {
        let tokens = tokens(text)?;
        self.walk(&tokens, Side::Raw)
    }

    /// The arguments of `#input=<text>`: input options, then `-i {input}`.
    /// `{timeout}` stays in place for the plan to replace.
    ///
    /// # Errors
    ///
    /// The first token that is not of the table, or an `-i` that is not
    /// `-i {input}` at the end.
    pub fn input(&self, text: &str) -> Result<Vec<String>, RawError> {
        let tokens = tokens(text)?;
        let Some(at) = tokens.iter().position(|t| t == "-i") else {
            return Err(RawError::Input("there is no -i"));
        };
        if tokens.get(at + 1).map(String::as_str) != Some(INPUT) || at + 2 != tokens.len() {
            return Err(RawError::Input("-i is followed by {input} and nothing after it"));
        }
        let mut out = self.walk(tokens.get(..at).unwrap_or_default(), Side::Input)?;
        out.push("-i".into());
        out.push(INPUT.into());
        Ok(out)
    }

    fn walk(&self, tokens: &[String], side: Side) -> Result<Vec<String>, RawError> {
        let mut out = Vec::with_capacity(tokens.len());
        let mut seen: Vec<&str> = Vec::new();
        let mut at = 0;
        while let Some(token) = tokens.get(at) {
            at += 1;
            let def = option(token, side)?;
            if !def.repeat {
                if seen.contains(&token.as_str()) {
                    return Err(RawError::Duplicate { token: show(token) });
                }
                seen.push(token);
            }
            out.push(token.clone());
            if matches!(def.kind, Kind::Flag) {
                continue;
            }
            let Some(value) = tokens.get(at) else { return Err(RawError::NeedsValue { token: show(token) }) };
            at += 1;
            if value.starts_with('-') && time::int(value, -1, 0).is_err() && !numeric(value) {
                return Err(RawError::NeedsValue { token: show(token) });
            }
            let value = self.value(def, value).map_err(|why| RawError::Value {
                option: show(token),
                value: show(value),
                why,
            })?;
            out.push(value);
        }
        Ok(out)
    }

    /// Checks a value of the option's kind; returns it as it goes out.
    fn value(&self, def: &Def, value: &str) -> Result<String, String> {
        let ok = |r: Result<(), &'static str>| r.map(|()| value.to_owned()).map_err(str::to_owned);
        match def.kind {
            Kind::Flag => Err("this option takes no value".into()),
            Kind::Int(min, max) => ok(time::int(value, min, max).map(|_| ())),
            Kind::Float(min, max) => ok(time::float(value, min, max).map(|_| ())),
            Kind::Size => ok(time::size(value)),
            Kind::Bitrate => ok(time::bitrate(value)),
            Kind::Time => ok(time::time(value)),
            Kind::Rate => ok(time::rate(value)),
            Kind::Word(list) => ok(list.contains(&value).then_some(()).ok_or("not one of the values offered")),
            Kind::Name => ok(table::plain_name(value).then_some(()).ok_or("expected a name of letters, digits and _")),
            Kind::Flags(list) => ok(flags(value, list)),
            Kind::Encoder => self.codec(value).map(|()| value.to_owned()),
            Kind::Map => ok(map(value)),
            Kind::VideoFilter => filter::chain(value, Media::Video, self.fonts.as_ref()),
            Kind::AudioFilter => filter::chain(value, Media::Audio, None),
            Kind::Pairs(encoder) => ok(pairs(encoder, value)),
            Kind::Agent => ok(agent(value)),
            Kind::Timeout => ok(timeout(value)),
            Kind::Demuxer => ok(table::DEMUXERS
                .contains(&value)
                .then_some(())
                .ok_or("not one of: v4l2, alsa, dshow, avfoundation, gdigrab, x11grab, decklink")),
        }
    }

    fn codec(&self, name: &str) -> Result<(), String> {
        if name != "copy" && !table::codec_name(name) {
            return Err("a codec is a name of lowercase letters, digits, _ and -".into());
        }
        match &self.codecs {
            Some(known) if name != "copy" && !known.contains(name) => {
                Err(format!("this FFmpeg lists no codec of that name ({} known)", known.len()))
            }
            _ => Ok(()),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Raw,
    Input,
}

/// The table's entry of an argument, or why there is none.
fn option(token: &str, side: Side) -> Result<&'static Def, RawError> {
    if !token.starts_with('-') || token.len() < 2 {
        return Err(RawError::NotAnOption { token: show(token) });
    }
    let Some(def) = table::lookup(token) else {
        return Err(match table::refusal(token) {
            Some(why) => RawError::Refused { token: show(token), why },
            None => RawError::Unknown { token: show(token) },
        });
    };
    let fits = matches!((side, def.scope), (_, Scope::Both) | (Side::Raw, Scope::Output) | (Side::Input, Scope::Input));
    if !fits {
        let place = if side == Side::Raw { "#raw=" } else { "#input=" };
        return Err(RawError::WrongPlace { token: show(token), place });
    }
    Ok(def)
}

/// Tokens as a text that [`crate::split::quote_split`] reads back as them.
pub(crate) fn join(tokens: &[String]) -> Option<String> {
    let mut parts = Vec::with_capacity(tokens.len());
    for token in tokens {
        let plain = !token.is_empty() && !token.starts_with(['"', '\'']) && !token.contains([' ', '\t', '\r', '\n']);
        if plain {
            parts.push(token.clone());
        } else if !token.contains('"') && !token.is_empty() {
            parts.push(format!("\"{token}\""));
        } else if !token.contains('\'') && !token.is_empty() {
            parts.push(format!("'{token}'"));
        } else {
            return None;
        }
    }
    Some(parts.join(" "))
}

/// The tokens of a text, with the size limits applied before anything else.
fn tokens(text: &str) -> Result<Vec<String>, RawError> {
    if text.len() > MAX_BYTES {
        return Err(RawError::Size("longer than 1024 bytes"));
    }
    if text.chars().any(|c| c.is_control() && !matches!(c, ' ' | '\t' | '\r' | '\n')) {
        return Err(RawError::Size("not allowed to hold a control character"));
    }
    let tokens = quote_split(text)?;
    if tokens.len() > MAX_TOKENS {
        return Err(RawError::Size("more than 64 tokens"));
    }
    if tokens.iter().any(|t| t.len() > MAX_TOKEN) {
        return Err(RawError::Size("holding a token of more than 120 bytes"));
    }
    if tokens.is_empty() {
        return Err(RawError::Size("empty"));
    }
    Ok(tokens)
}

/// A token for a message: shortened, controls and URLs hidden.
pub(crate) fn show(token: &str) -> String {
    if token.contains("://") {
        return "<url>".into();
    }
    let mut shown: String = token.chars().take(40).map(|c| if c.is_control() { '?' } else { c }).collect();
    if token.chars().count() > 40 {
        shown.push_str("...");
    }
    shown
}

fn numeric(value: &str) -> bool {
    value.strip_prefix('-').is_some_and(|rest| rest.bytes().next().is_some_and(|b| b.is_ascii_digit()))
}

/// `nobuffer+discardcorrupt`, `+low_delay`, `-nobuffer`.
fn flags(value: &str, list: &[&str]) -> Result<(), &'static str> {
    let body = value.strip_prefix(['+', '-']).unwrap_or(value);
    if body.is_empty() {
        return Err("expected flag names");
    }
    let known = body.split(['+', '-']).all(|n| list.contains(&n));
    if known { Ok(()) } else { Err("a flag that is not offered") }
}

/// `0:v:0`, `0:a`, `0:a:1?`.
fn map(value: &str) -> Result<(), &'static str> {
    let body = value.strip_suffix('?').unwrap_or(value);
    let parts: Vec<&str> = body.split(':').collect();
    let kind = matches!(parts.get(1), Some(&("v" | "a")));
    let index = parts.get(2).is_none_or(|n| n.len() == 1 && n.bytes().all(|b| b.is_ascii_digit()));
    if parts.first() == Some(&"0") && kind && index && parts.len() <= 3 {
        Ok(())
    } else {
        Err("only 0:v, 0:a, 0:v:N or 0:a:N (N a digit) can be mapped")
    }
}

/// `level=5.1:high-tier=0`, up to 12 pairs of the encoder's [`params`] keys.
fn pairs(encoder: params::Encoder, value: &str) -> Result<(), &'static str> {
    let list: Vec<&str> = value.split(':').collect();
    let shaped = |v: &str| {
        (1..=24).contains(&v.len())
            && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-')
    };
    if list.len() > 12 || !list.iter().all(|p| p.split_once('=').is_some_and(|(_, v)| shaped(v))) {
        return Err("expected up to 12 name=value pairs joined by :");
    }
    if list.iter().filter_map(|p| p.split_once('=')).all(|(k, _)| params::known(encoder, k)) {
        Ok(())
    } else {
        Err("a setting that is not offered (some write or read files); a template of the ffmpeg: section takes any")
    }
}

/// `go2rtc/ffmpeg`: letters and digits first, then `._/-`.
fn agent(value: &str) -> Result<(), &'static str> {
    let first = value.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric());
    if first
        && value.len() <= 64
        && value.bytes().all(|b| b.is_ascii_alphanumeric() || b"._/-".contains(&b))
        && !value.contains("//")
    {
        Ok(())
    } else {
        Err("a user agent is letters, digits and ._/- , starting with a letter or digit")
    }
}

/// `{timeout}` or microseconds.
fn timeout(value: &str) -> Result<(), &'static str> {
    if value == TIMEOUT {
        return Ok(());
    }
    time::int(value, 1, 3_600_000_000).map(|_| ())
}

#[cfg(test)]
mod filter_tests;
#[cfg(test)]
mod fuzz_tests;
#[cfg(test)]
mod mod_tests;
#[cfg(test)]
mod time_tests;
