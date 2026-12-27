//! The query of a capture: `seconds` and, on oxrtc's own route, `format`
//! (F21D2, D152). Pure, so that the fuzz target and the routes read one
//! function.
//!
//! `go tool pprof -seconds=N` asks `profile?seconds=N`. Go's `net/http/pprof`
//! (so MediaMTX 1.21.3's) takes no `seconds`, `0` or a word as 30 and has no
//! longest capture: a request for `seconds=3600` holds a profile for an
//! hour. oxrtc answers `400` for what is not a whole number of seconds or is
//! more than `profiling.max_seconds`, and never captures longer.

use axum::http::StatusCode;

/// Seconds a capture lasts when the request names none (`go tool pprof`'s
/// own default).
pub(crate) const DEFAULT_SECONDS: u64 = 30;

/// How the capture is written (`GET /api/v1/profile` only: the pprof routes
/// always answer pprof).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    /// pprof's `profile.proto`, what `go tool pprof` reads.
    Pprof,
    /// Collapsed stacks (`a;b;c N`), the flame graph tools' input.
    Folded,
    /// A table, for a person with `curl`.
    Top,
}

/// A refused query: what to say, never the value given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Refused(pub(crate) &'static str);

impl Refused {
    pub(crate) fn status(self) -> StatusCode {
        StatusCode::BAD_REQUEST
    }
}

/// What a capture asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Capture {
    /// How long, 1 to the configured longest.
    pub(crate) seconds: u64,
    /// In what form.
    pub(crate) format: Format,
}

/// Reads `seconds` (and `format` when `formats` is set) from the pairs of a
/// query; `longest` is `profiling.max_seconds`.
pub(crate) fn parse<'a>(
    pairs: impl IntoIterator<Item = (&'a str, &'a str)>,
    longest: u64,
    formats: bool,
) -> Result<Capture, Refused> {
    let longest = longest.max(1);
    let mut seconds = None;
    let mut format = Format::Pprof;
    for (key, value) in pairs {
        match key {
            "seconds" if seconds.is_none() => seconds = Some(value),
            "format" if formats => {
                format = match value {
                    "pprof" | "" => Format::Pprof,
                    "folded" => Format::Folded,
                    "top" => Format::Top,
                    _ => return Err(Refused("format must be pprof, folded or top")),
                }
            }
            _ => {}
        }
    }
    let seconds = match seconds {
        None | Some("") => DEFAULT_SECONDS.min(longest),
        Some(text) => {
            if text.len() > 9 || !text.bytes().all(|b| b.is_ascii_digit()) {
                return Err(Refused("seconds must be a whole number"));
            }
            let n: u64 = text.parse().map_err(|_| Refused("seconds must be a whole number"))?;
            match n {
                // Go's `0` is its default; so is oxrtc's.
                0 => DEFAULT_SECONDS.min(longest),
                n if n > longest => return Err(Refused("seconds is more than profiling.max_seconds")),
                n => n,
            }
        }
    };
    Ok(Capture { seconds, format })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(query: &str, longest: u64, formats: bool) -> Result<Capture, Refused> {
        let pairs: Vec<(String, String)> =
            form_urlencoded::parse(query.as_bytes()).map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
        parse(pairs.iter().map(|(k, v)| (k.as_str(), v.as_str())), longest, formats)
    }

    #[test]
    fn no_seconds_is_the_default_cut_to_the_longest() {
        assert_eq!(of("", 60, false).unwrap().seconds, 30);
        assert_eq!(of("seconds=", 60, false).unwrap().seconds, 30);
        assert_eq!(of("", 10, false).unwrap().seconds, 10, "the default never exceeds the longest");
        assert_eq!(of("seconds=0", 60, false).unwrap().seconds, 30, "Go's 0 is its default");
    }

    #[test]
    fn seconds_within_the_longest_are_read_and_beyond_it_are_refused() {
        assert_eq!(of("seconds=1", 60, false).unwrap().seconds, 1);
        assert_eq!(of("seconds=60", 60, false).unwrap().seconds, 60);
        assert_eq!(of("seconds=61", 60, false), Err(Refused("seconds is more than profiling.max_seconds")));
        assert_eq!(of("seconds=11", 10, false).unwrap_err().status(), StatusCode::BAD_REQUEST);
        for bad in ["seconds=-1", "seconds=1.5", "seconds=ten", "seconds=%2B5", "seconds=99999999999999999999"] {
            assert_eq!(of(bad, 60, false), Err(Refused("seconds must be a whole number")), "{bad}");
        }
    }

    #[test]
    fn the_format_is_read_only_where_it_is_asked_for() {
        assert_eq!(of("format=folded", 60, true).unwrap().format, Format::Folded);
        assert_eq!(of("format=top", 60, true).unwrap().format, Format::Top);
        assert_eq!(of("format=pprof", 60, true).unwrap().format, Format::Pprof);
        assert_eq!(of("", 60, true).unwrap().format, Format::Pprof);
        assert_eq!(of("format=svg", 60, true), Err(Refused("format must be pprof, folded or top")));
        assert_eq!(of("format=svg", 60, false).unwrap().format, Format::Pprof, "pprof routes ignore it");
    }

    #[test]
    fn the_first_seconds_wins_and_other_keys_are_ignored() {
        assert_eq!(of("seconds=5&seconds=50&debug=1&hz=999", 60, true).unwrap().seconds, 5);
    }
}
