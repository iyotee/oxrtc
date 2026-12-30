//! A segment's path made of a template, and read back: written by hand, one
//! pass over each part, no regular expression and nothing tried twice. What
//! follows `%path` in a part has a fixed width (`%z` says its own in its first
//! or last character), so it is taken from the end and the name is what is
//! left.

use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::{Offset, TimeZone};

use crate::name::{self, MAX_COMPONENT_LEN};
use crate::template::{PathTemplate, TemplateError, Token, Var};

/// What a segment's path says of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentName {
    /// The stream.
    pub stream: String,
    /// The wall time of the segment's first sample, to the microsecond (to the
    /// second without `%f`).
    pub start: SystemTime,
    /// The UTC offset, in seconds, of the time as the name writes it: its
    /// `%z`, else the zone the store reads with.
    pub offset_s: i32,
}

/// A wall time as the variables write it.
struct Stamp {
    time: DateTime,
    micros: u32,
    offset_s: i32,
    unix_s: u64,
}

impl Stamp {
    fn new(start: SystemTime, zone: &TimeZone) -> Result<Self, TemplateError> {
        let since = start.duration_since(UNIX_EPOCH).map_err(|_| TemplateError::Clock)?;
        let zoned = Timestamp::try_from(start).map_err(|_| TemplateError::Clock)?.to_zoned(zone.clone());
        // `%s` holds ten digits, `%Y` four.
        if since.as_secs() > 9_999_999_999 || !(0..=9999).contains(&zoned.year()) {
            return Err(TemplateError::Clock);
        }
        Ok(Self {
            time: zoned.datetime(),
            micros: since.subsec_micros(),
            offset_s: zoned.offset().seconds(),
            unix_s: since.as_secs(),
        })
    }

    fn write(&self, var: Var, stream: &str, out: &mut String) {
        use std::fmt::Write as _;
        // Writing to a string does not fail.
        let _ = match var {
            Var::Stream => out.write_str(stream),
            Var::Year => write!(out, "{:04}", self.time.year()),
            Var::Month => write!(out, "{:02}", self.time.month()),
            Var::Day => write!(out, "{:02}", self.time.day()),
            Var::Hour => write!(out, "{:02}", self.time.hour()),
            Var::Minute => write!(out, "{:02}", self.time.minute()),
            Var::Second => write!(out, "{:02}", self.time.second()),
            Var::Micros => write!(out, "{:06}", self.micros),
            Var::Zone if self.offset_s == 0 => out.write_str("Z"),
            Var::Zone => {
                let (sign, off) = (if self.offset_s < 0 { '-' } else { '+' }, self.offset_s.unsigned_abs());
                write!(out, "{sign}{:02}{:02}", off / 3600, off / 60 % 60)
            }
            // Ten digits even for a clock that starts at 1970 (a board with
            // no battery), which would otherwise be a name nothing reads back.
            Var::Unix => write!(out, "{:010}", self.unix_s),
        };
    }
}

impl PathTemplate {
    /// The path of the segment of `stream` whose first sample is at `start`,
    /// absolute and under [`Self::root`].
    pub fn encode(&self, stream: &str, start: SystemTime, zone: &TimeZone) -> Result<PathBuf, TemplateError> {
        if !name::is_stream_name(stream) {
            return Err(TemplateError::Name);
        }
        let stamp = Stamp::new(start, zone)?;
        let mut path = self.root.clone();
        for part in &self.parts {
            path.push(self.part(part, stream, &stamp)?);
        }
        Ok(path)
    }

    /// One part of a path: the name as it is, or escaped where this system
    /// would read the part as something else.
    fn part(&self, tokens: &[Token], stream: &str, stamp: &Stamp) -> Result<String, TemplateError> {
        let fits = |part: &str| part.len() <= MAX_COMPONENT_LEN && !self.platform.misreads(part);
        let write = |stream: &str| {
            let mut out = String::new();
            for token in tokens {
                match token {
                    Token::Text(text) => out.push_str(text),
                    Token::Var(var) => stamp.write(*var, stream, &mut out),
                }
            }
            out
        };
        let plain = write(stream);
        if fits(&plain) {
            return Ok(plain);
        }
        if tokens.contains(&Token::Var(Var::Stream)) && name::escapable(stream) {
            let escaped = write(&name::escape(stream));
            if fits(&escaped) {
                return Ok(escaped);
            }
        }
        Err(TemplateError::Component)
    }

    /// The leading directories below the root that are the same for every
    /// segment of `stream`: where its segments are looked for.
    pub fn stream_dirs(&self, stream: &str) -> Result<Vec<String>, TemplateError> {
        if !name::is_stream_name(stream) {
            return Err(TemplateError::Name);
        }
        // No time variable in these parts, so no time is written.
        let stamp = Stamp::new(UNIX_EPOCH, &TimeZone::UTC)?;
        let directories = self.parts.len().saturating_sub(1);
        self.parts
            .iter()
            .take(directories)
            .take_while(|part| part.iter().all(|t| matches!(t, Token::Text(_) | Token::Var(Var::Stream))))
            .map(|part| self.part(part, stream, &stamp))
            .collect()
    }

    /// What `path` says of a segment, or `None` when it is no segment of this
    /// template. `zone` is used where the template holds neither `%z` nor
    /// `%s`.
    pub fn decode(&self, path: &Path, zone: &TimeZone) -> Option<SegmentName> {
        let below = path.strip_prefix(&self.root).ok()?;
        let mut parts = below.components();
        let mut fields = Fields::default();
        for tokens in &self.parts {
            let Component::Normal(part) = parts.next()? else { return None };
            fields.part(tokens, part.to_str()?)?;
        }
        if parts.next().is_some() {
            return None;
        }
        fields.name(zone)
    }
}

/// The variables read so far; one written twice must say the same.
#[derive(Default)]
struct Fields {
    stream: Option<String>,
    numbers: [Option<u64>; 8],
    offset_s: Option<i32>,
}

/// Where a number of [`Fields::numbers`] is kept, and its digits.
fn number(var: Var) -> Option<(usize, usize)> {
    match var {
        Var::Year => Some((0, 4)),
        Var::Month => Some((1, 2)),
        Var::Day => Some((2, 2)),
        Var::Hour => Some((3, 2)),
        Var::Minute => Some((4, 2)),
        Var::Second => Some((5, 2)),
        Var::Micros => Some((6, 6)),
        Var::Unix => Some((7, 10)),
        Var::Stream | Var::Zone => None,
    }
}

fn once<T: PartialEq>(slot: &mut Option<T>, value: T) -> Option<()> {
    match slot {
        Some(held) => (*held == value).then_some(()),
        None => {
            *slot = Some(value);
            Some(())
        }
    }
}

impl Fields {
    /// Reads one part of a path against its tokens.
    fn part(&mut self, tokens: &[Token], text: &str) -> Option<()> {
        let at = tokens.iter().position(|t| *t == Token::Var(Var::Stream)).unwrap_or(tokens.len());
        let (before, from) = tokens.split_at_checked(at)?;
        let mut rest = text;
        for token in before {
            rest = self.front(token, rest)?;
        }
        let Some((_, after)) = from.split_first() else {
            return rest.is_empty().then_some(());
        };
        for token in after.iter().rev() {
            rest = self.back(token, rest)?;
        }
        once(&mut self.stream, name::unescape(rest)?)
    }

    /// Takes `token` from the start of `text`.
    fn front<'a>(&mut self, token: &Token, text: &'a str) -> Option<&'a str> {
        let var = match token {
            Token::Text(expected) => return text.strip_prefix(expected.as_str()),
            Token::Var(var) => *var,
        };
        let width = match number(var) {
            Some((_, digits)) => digits,
            None if text.starts_with('Z') => 1,
            None => 5,
        };
        let (value, rest) = text.split_at_checked(width)?;
        self.value(var, value)?;
        Some(rest)
    }

    /// Takes `token` from the end of `text`.
    fn back<'a>(&mut self, token: &Token, text: &'a str) -> Option<&'a str> {
        let var = match token {
            Token::Text(expected) => return text.strip_suffix(expected.as_str()),
            Token::Var(var) => *var,
        };
        let width = match number(var) {
            Some((_, digits)) => digits,
            None if text.ends_with('Z') => 1,
            None => 5,
        };
        let (rest, value) = text.split_at_checked(text.len().checked_sub(width)?)?;
        self.value(var, value)?;
        Some(rest)
    }

    fn value(&mut self, var: Var, text: &str) -> Option<()> {
        let digits = |text: &str| text.bytes().all(|b| b.is_ascii_digit()).then(|| text.parse::<u64>().ok()).flatten();
        if let Some((slot, _)) = number(var) {
            let value = digits(text)?;
            return once(self.numbers.get_mut(slot)?, value);
        }
        let offset = if text == "Z" {
            0
        } else {
            let sign = match text.get(..1)? {
                "+" => 1,
                "-" => -1,
                _ => return None,
            };
            let (hours, minutes) = (digits(text.get(1..3)?)?, digits(text.get(3..5)?)?);
            if hours > 25 || minutes > 59 {
                return None;
            }
            sign * i32::try_from(hours * 3600 + minutes * 60).ok()?
        };
        once(&mut self.offset_s, offset)
    }

    /// The segment the fields name: `%s` says the instant by itself, the date
    /// otherwise, in `%z`'s offset or in `zone`.
    fn name(self, zone: &TimeZone) -> Option<SegmentName> {
        let [year, month, day, hour, minute, second, micros, unix] = self.numbers;
        let micros = u32::try_from(micros.unwrap_or(0)).ok()?;
        let seconds = match unix {
            Some(seconds) => seconds,
            None => {
                let time = DateTime::new(
                    i16::try_from(year?).ok()?,
                    i8::try_from(month?).ok()?,
                    i8::try_from(day?).ok()?,
                    i8::try_from(hour?).ok()?,
                    i8::try_from(minute?).ok()?,
                    i8::try_from(second?).ok()?,
                    0,
                )
                .ok()?;
                let instant = match self.offset_s {
                    Some(offset) => Offset::from_seconds(offset).ok()?.to_timestamp(time).ok()?,
                    None => zone.to_ambiguous_timestamp(time).compatible().ok()?,
                };
                u64::try_from(instant.as_second()).ok()?
            }
        };
        let start = UNIX_EPOCH.checked_add(Duration::new(seconds, micros.checked_mul(1000)?))?;
        let offset_s = match self.offset_s {
            Some(offset) => offset,
            None => zone.to_offset(Timestamp::try_from(start).ok()?).seconds(),
        };
        Some(SegmentName { stream: self.stream?, start, offset_s })
    }
}

#[cfg(test)]
#[path = "codec_tests.rs"]
mod tests;
