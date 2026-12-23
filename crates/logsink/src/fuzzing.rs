//! Behind the `fuzzing` feature (and in the crate's own tests): the harness
//! `fuzz/fuzz_targets/log_line.rs` drives and the property tests of
//! `fuzzing_tests.rs` run at `cargo test` time.
//!
//! `log_line` builds one event from `data` (a level, a module, a message,
//! up to 20 fields, hostile bytes included, and a secret the scrubber must
//! hide) and writes it in every layout at every time style. Every line must
//! be one line without a raw control character, bounded, free of the
//! registered secret, and, in `json` and `jsonl`, read back by an
//! independent reader written here (a flat JSON object, strict strings)
//! with the keys the layout declares and no key twice.

use std::borrow::Cow;

use tracing_core::Level;

use crate::format::{Event, Format, render};
use crate::time::{Stamp, TimeStyle};

/// A value of the flat objects the reader accepts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Json {
    /// A string, escapes resolved.
    Str(String),
    /// A number, as written.
    Num(String),
}

/// The independent reader: one flat JSON object of strings and integers,
/// in the order written. `Err` says what is wrong with the text.
///
/// # Errors
///
/// A text that is not exactly one object of that shape.
pub fn parse_object(text: &str) -> Result<Vec<(String, Json)>, String> {
    let mut p = Reader { rest: text };
    p.expect('{')?;
    let mut pairs = Vec::new();
    loop {
        let key = p.string()?;
        p.expect(':')?;
        let value = if p.rest.starts_with('"') { Json::Str(p.string()?) } else { Json::Num(p.number()?) };
        pairs.push((key, value));
        match p.next()? {
            ',' => {}
            '}' => break,
            other => return Err(format!("{other:?} where , or }} was expected")),
        }
    }
    if p.rest.is_empty() { Ok(pairs) } else { Err("text after the object".to_owned()) }
}

struct Reader<'a> {
    rest: &'a str,
}

impl Reader<'_> {
    fn next(&mut self) -> Result<char, String> {
        let c = self.rest.chars().next().ok_or("the text ends early")?;
        self.rest = self.rest.get(c.len_utf8()..).unwrap_or_default();
        Ok(c)
    }

    fn expect(&mut self, want: char) -> Result<(), String> {
        match self.next()? {
            c if c == want => Ok(()),
            c => Err(format!("{c:?} where {want:?} was expected")),
        }
    }

    fn number(&mut self) -> Result<String, String> {
        let end = self.rest.find(|c: char| !(c.is_ascii_digit() || c == '-')).unwrap_or(self.rest.len());
        let (digits, rest) = self.rest.split_at(end);
        let body = digits.strip_prefix('-').unwrap_or(digits);
        if body.is_empty() || (body.len() > 1 && body.starts_with('0')) {
            return Err(format!("{digits:?} is not an integer"));
        }
        self.rest = rest;
        Ok(digits.to_owned())
    }

    fn string(&mut self) -> Result<String, String> {
        self.expect('"')?;
        let mut out = String::new();
        loop {
            match self.next()? {
                '"' => return Ok(out),
                '\\' => match self.next()? {
                    c @ ('"' | '\\' | '/') => out.push(c),
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    other => return Err(format!("the escape \\{other} is not one this writer makes")),
                },
                c if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') => {
                    return Err(format!("a raw control character {c:?} in a string"));
                }
                c => out.push(c),
            }
        }
    }
}

/// Reads bytes as a script of choices (a missing byte is 0).
struct Script<'a>(&'a [u8]);

impl Script<'_> {
    fn byte(&mut self) -> u8 {
        let (first, rest) = self.0.split_first().map_or((0, &[][..]), |(f, r)| (*f, r));
        self.0 = rest;
        first
    }

    fn below(&mut self, n: usize) -> usize {
        usize::from(self.byte()) % n.max(1)
    }

    /// A piece of text: a hostile one from the list, or a run of the script's
    /// own bytes (lossily read as UTF-8), possibly long.
    fn text(&mut self, secret: &str) -> String {
        const HOSTILE: &[&str] = &[
            "",
            "plain",
            "level",
            "time",
            "message",
            "module",
            "field_level",
            "a\"b",
            "back\\slash",
            "new\nline",
            "cr\rlf\r\n00:00:00.000 ERR [api] forged",
            "nul\u{0}byte\u{1b}[31mred",
            "caf\u{e9} \u{1f600} \u{2028}",
            "{\"level\":\"error\"}",
            "key=value \"quoted\"",
        ];
        match self.byte() % 5 {
            0 => (*HOSTILE.get(self.below(HOSTILE.len())).unwrap_or(&"")).to_owned(),
            1 => format!("before {secret} after"),
            2 => format!("rtsp://admin:{secret}@cam/{}", "x".repeat(self.below(4000))),
            3 => "y".repeat(self.below(255) * 20),
            _ => {
                let len = self.below(48);
                let bytes: Vec<u8> = (0..len).map(|_| self.byte()).collect();
                String::from_utf8_lossy(&bytes).into_owned()
            }
        }
    }
}

/// The secret the scrubber of the harness hides.
const SECRET: &str = "s3cr3t-Value-7";

/// The scrubber of the harness: the registered secret, wherever it is.
fn hide(text: &str) -> Cow<'_, str> {
    if text.contains(SECRET) { Cow::Owned(text.replace(SECRET, "***")) } else { Cow::Borrowed(text) }
}

/// The most bytes a line may take: every piece is cut (`line::MAX_*`), a
/// piece may double when quoted or escaped, and a debug-quoted value may
/// grow up to seven times its escaped characters.
const MAX_LINE: usize = 64 * 1024;

/// Writes the event `data` says in every layout and checks the line. `Err`
/// names the invariant that broke.
///
/// # Errors
///
/// A line that is not one line, not bounded, not valid JSON where it must
/// be, with a key twice, or that carries the registered secret.
pub fn log_line(data: &[u8]) -> Result<(), String> {
    let mut s = Script(data);
    let levels = [Level::TRACE, Level::DEBUG, Level::INFO, Level::WARN, Level::ERROR];
    let level = levels.get(s.below(5)).copied().unwrap_or(Level::INFO);
    let module = s.text(SECRET);
    let message = s.text(SECRET);
    let fields: Vec<(String, String)> = (0..s.below(21)).map(|_| (s.text(SECRET), s.text(SECRET))).collect();
    let borrowed: Vec<(&str, String)> = fields.iter().map(|(n, v)| (n.as_str(), v.clone())).collect();
    let event = Event { level, module: &module, message: &message, fields: &borrowed };
    let raw = i64::from_le_bytes([s.byte(), s.byte(), s.byte(), s.byte(), s.byte(), s.byte(), s.byte(), s.byte()]);
    let nanos = i128::from(raw) * (i128::try_from(s.below(4)).unwrap_or(0) * 1_000 + 1);
    let offset = i32::from(i16::from_le_bytes([s.byte(), s.byte()])) * 2;
    let stamp = Stamp { unix_nanos: nanos, offset_seconds: offset };
    for layout in [Format::Text, Format::Color, Format::Json, Format::Jsonl] {
        for time in [
            TimeStyle::Default,
            TimeStyle::None,
            TimeStyle::UnixMs,
            TimeStyle::UnixMicro,
            TimeStyle::UnixNano,
            TimeStyle::Rfc3339,
        ] {
            let line = render(layout, time, stamp, &event, &hide);
            check(layout, time, &line, SECRET)?;
        }
    }
    Ok(())
}

fn check(layout: Format, time: TimeStyle, line: &str, secret: &str) -> Result<(), String> {
    let what = format!("{layout:?} {time:?}");
    // The colour line carries its own escape sequences; every other control
    // character is a defect there too.
    let stripped = if layout == Format::Color { line.replace('\u{1b}', "") } else { line.to_owned() };
    if let Some(c) = stripped.chars().find(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')) {
        return Err(format!("{what}: a raw control character {c:?}"));
    }
    if line.len() > MAX_LINE {
        return Err(format!("{what}: {} bytes", line.len()));
    }
    if line.contains(secret) {
        return Err(format!("{what}: the registered secret survived"));
    }
    if !matches!(layout, Format::Json | Format::Jsonl) {
        return Ok(());
    }
    let pairs = parse_object(line).map_err(|e| format!("{what}: {e}"))?;
    let mut keys: Vec<&str> = pairs.iter().map(|(k, _)| k.as_str()).collect();
    keys.sort_unstable();
    if keys.windows(2).any(|w| w.first() == w.get(1)) {
        return Err(format!("{what}: a key twice"));
    }
    let needed: &[&str] =
        if layout == Format::Json { &["level", "message", "module"] } else { &["level", "message", "timestamp"] };
    if let Some(missing) = needed.iter().find(|k| !keys.contains(k)) {
        return Err(format!("{what}: no {missing}"));
    }
    if layout == Format::Jsonl && keys.len() != 3 {
        return Err(format!("{what}: jsonl carries {keys:?}"));
    }
    if layout == Format::Json && time == TimeStyle::None && keys.contains(&"time") {
        return Err(format!("{what}: a time that was switched off"));
    }
    Ok(())
}

#[cfg(test)]
#[path = "fuzzing_tests.rs"]
mod tests;
