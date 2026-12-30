//! How the console's lines are written, applied live (F22LG2): `log.format`
//! and `log.time`, read with the levels at every start and every reload.
//!
//! The layouts and the time arithmetic are `oxrtc_logsink::{format, time}`;
//! this file decides which one is in force, and keeps it where every event
//! reads it without a lock.

use std::io::IsTerminal;
use std::sync::atomic::{AtomicU32, Ordering};

use oxrtc_api::config::LogSection;
use oxrtc_logsink::format::Format;
use oxrtc_logsink::time::TimeStyle;

/// What the empty `log.format` is decided from: colour only where a person
/// reads the lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Terminal {
    /// Standard output is a terminal.
    pub is_terminal: bool,
    /// Standard error is a terminal.
    pub stderr_terminal: bool,
    /// `NO_COLOR` is set (no-color.org: any non-empty value).
    pub no_color: bool,
    /// Windows: its console takes ANSI only in a terminal that says so
    /// (`WT_SESSION` or `TERM` set); elsewhere always.
    pub ansi: bool,
}

impl Terminal {
    /// What this process's standard output and environment are.
    pub fn detect() -> Self {
        let set = |name: &str| std::env::var_os(name).is_some_and(|v| !v.is_empty());
        Self {
            is_terminal: std::io::stdout().is_terminal(),
            stderr_terminal: std::io::stderr().is_terminal(),
            no_color: set("NO_COLOR"),
            ansi: !cfg!(windows) || set("WT_SESSION") || set("TERM"),
        }
    }

    /// Whether the empty `log.format` paints at all: a person reads standard
    /// output or standard error. Which sinks get the colours is
    /// [`Terminal::paints`]'s question.
    pub fn colors(self) -> bool {
        self.paints(self.is_terminal) || self.paints(self.stderr_terminal)
    }

    /// Whether a stream that is (`tty`) or is not a terminal takes the colour
    /// of the empty `log.format`; a file never does.
    pub fn paints(self, tty: bool) -> bool {
        tty && !self.no_color && self.ansi
    }
}

/// The layout and the time in force: one atomic, read by every event.
#[derive(Debug, Default)]
pub struct Style(AtomicU32);

const TIMES: [TimeStyle; 6] = [
    TimeStyle::Default,
    TimeStyle::None,
    TimeStyle::UnixMs,
    TimeStyle::UnixMicro,
    TimeStyle::UnixNano,
    TimeStyle::Rfc3339,
];
const FORMATS: [Format; 4] = [Format::Text, Format::Color, Format::Json, Format::Jsonl];

impl Style {
    /// Puts `layout` and `time` in force; `auto` says that `log.format` named
    /// no layout, so colour goes to terminals only.
    pub fn set(&self, layout: Format, time: TimeStyle, auto: bool) {
        let f = FORMATS.iter().position(|f| *f == layout).unwrap_or(0);
        let t = TIMES.iter().position(|t| *t == time).unwrap_or(0);
        let auto = if auto { AUTO } else { 0 };
        self.0.store(u32::try_from(f * 16 + t).unwrap_or(0) | auto, Ordering::Relaxed);
    }

    /// The layout and the time in force.
    pub fn get(&self) -> (Format, TimeStyle) {
        let packed = usize::try_from(self.0.load(Ordering::Relaxed) & !AUTO).unwrap_or(0);
        (FORMATS.get(packed / 16).copied().unwrap_or_default(), TIMES.get(packed % 16).copied().unwrap_or_default())
    }

    /// Whether the colour in force, if any, was chosen for a terminal and not
    /// asked for by name.
    pub fn auto_colour(&self) -> bool {
        self.0.load(Ordering::Relaxed) & AUTO != 0 && self.get().0 == Format::Color
    }
}

/// The bit of [`Style`] that says `log.format` named no layout.
const AUTO: u32 = 1 << 8;

/// What `section` asks for, and what it says that is not a format or a
/// time (said in the log by the caller, and refused by a reload: a start
/// warns and uses the default).
pub fn choose(section: &LogSection, terminal: Terminal) -> (Format, TimeStyle, Vec<String>) {
    let mut said = Vec::new();
    let auto = if terminal.colors() { Format::Color } else { Format::Text };
    let layout = match section.format.as_str() {
        "" => auto,
        name => Format::parse(name).unwrap_or_else(|| {
            said.push(format!("log.format {name:?} is not a format: {}", Format::NAMES));
            auto
        }),
    };
    let time = match section.time.as_deref() {
        None => TimeStyle::Default,
        Some(name) => TimeStyle::parse(name).unwrap_or_else(|| {
            said.push(format!("log.time {name:?} is not a time: {}", TimeStyle::NAMES));
            TimeStyle::Default
        }),
    };
    (layout, time, said)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn section(format: &str, time: Option<&str>) -> LogSection {
        LogSection { format: format.to_owned(), time: time.map(str::to_owned), ..LogSection::default() }
    }

    const TERMINAL: Terminal = Terminal { is_terminal: true, stderr_terminal: false, no_color: false, ansi: true };

    #[test]
    fn the_empty_format_paints_only_where_a_person_reads() {
        let pick = |t| choose(&section("", None), t).0;
        assert_eq!(pick(TERMINAL), Format::Color);
        assert_eq!(pick(Terminal { is_terminal: false, ..TERMINAL }), Format::Text, "a pipe or a file");
        assert_eq!(pick(Terminal { no_color: true, ..TERMINAL }), Format::Text, "NO_COLOR");
        assert_eq!(pick(Terminal { ansi: false, ..TERMINAL }), Format::Text, "a Windows console without ANSI");
    }

    #[test]
    fn a_named_format_is_taken_whatever_the_terminal() {
        for (name, want) in
            [("text", Format::Text), ("color", Format::Color), ("json", Format::Json), ("jsonl", Format::Jsonl)]
        {
            let (layout, _, said) = choose(&section(name, None), Terminal::default());
            assert_eq!((layout, said.is_empty()), (want, true), "{name}");
        }
    }

    #[test]
    fn a_format_or_a_time_that_is_not_one_is_said_and_the_default_stands() {
        let (layout, time, said) = choose(&section("xml", Some("15:04:05")), Terminal::default());
        assert_eq!((layout, time), (Format::Text, TimeStyle::Default));
        assert_eq!(said.len(), 2, "{said:?}");
        assert!(said[0].contains("text, color, json, jsonl"), "{said:?}");
        assert!(said[1].contains("UNIXMS"), "{said:?}");
    }

    #[test]
    fn an_empty_time_is_no_time_and_an_absent_one_the_formats_own() {
        assert_eq!(choose(&section("", Some("")), Terminal::default()).1, TimeStyle::None);
        assert_eq!(choose(&section("", None), Terminal::default()).1, TimeStyle::Default);
        assert_eq!(choose(&section("", Some("UNIXNANO")), Terminal::default()).1, TimeStyle::UnixNano);
    }

    #[test]
    fn the_style_in_force_round_trips_every_pair() {
        let style = Style::default();
        assert_eq!(style.get(), (Format::Text, TimeStyle::Default));
        for layout in FORMATS {
            for time in TIMES {
                style.set(layout, time, false);
                assert_eq!(style.get(), (layout, time));
            }
        }
    }
}
