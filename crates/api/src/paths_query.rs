//! The query of `GET /api/paths`: `itemsPerPage`, `page` and `name`, read as
//! MediaMTX 1.21.3 reads them (`internal/api/paginate.go`), N-PATHS-REGEX PA1.
//!
//! What was measured on the binary (`scripts/paths_golden_diff.py record`):
//! both numbers are Go's `strconv.ParseUint(s, 10, 31)`, so a sign, a space,
//! an underscore or a letter is `strconv.ParseUint: parsing "x": invalid
//! syntax` and a value over 2^31-1 is `... value out of range` (the syntax is
//! judged first); `itemsPerPage=0` is `invalid items per page`; an empty
//! value is the default; the page count is 0 for an empty list and the
//! slice of a page past the end is empty, not an error. One difference, on
//! purpose and as the native control API's lists have it
//! ([`crate::control_v1::page`]): `itemsPerPage` is at most 1,000 (MediaMTX
//! takes 2^31-1, and a page of a million is a million items in one answer),
//! refused rather than cut so that a client counting on a wider page knows.

use crate::routes::Query;

/// `itemsPerPage` when the query has none.
pub(crate) const DEFAULT_ITEMS_PER_PAGE: usize = 100;
/// The widest page.
pub(crate) const MAX_ITEMS_PER_PAGE: usize = 1000;
/// The largest number of a `ParseUint(s, 10, 31)`: 2^31 - 1.
const MAX_NUMBER: u32 = 2_147_483_647;
/// Longest part of a refused value an error quotes back, in characters.
const MAX_QUOTED: usize = 64;

/// A read query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PathsQuery {
    pub(crate) items_per_page: usize,
    pub(crate) page: usize,
    /// `name=`: one path instead of a page.
    pub(crate) name: Option<String>,
}

impl PathsQuery {
    /// Reads the query; the refusal is the error's text, MediaMTX's words.
    pub(crate) fn read(query: &Query) -> Result<Self, String> {
        let items_per_page = match query.first("itemsPerPage") {
            None => DEFAULT_ITEMS_PER_PAGE,
            Some(raw) => {
                let value = parse_uint31(raw)?;
                if value == 0 {
                    return Err("invalid items per page".to_owned());
                }
                let value = usize::try_from(value).unwrap_or(usize::MAX);
                if value > MAX_ITEMS_PER_PAGE {
                    return Err(format!("items per page is over {MAX_ITEMS_PER_PAGE}"));
                }
                value
            }
        };
        let page = match query.first("page") {
            None => 0,
            Some(raw) => usize::try_from(parse_uint31(raw)?).unwrap_or(usize::MAX),
        };
        Ok(Self { items_per_page, page, name: query.first("name").map(str::to_owned) })
    }

    /// The window of `len` items this page holds, and the page count.
    pub(crate) fn window(&self, len: usize) -> (std::ops::Range<usize>, usize) {
        if len == 0 {
            return (0..0, 0);
        }
        let start = self.page.saturating_mul(self.items_per_page).min(len);
        let end = start.saturating_add(self.items_per_page).min(len);
        (start..end, len.div_ceil(self.items_per_page))
    }
}

/// Go's `strconv.ParseUint(s, 10, 31)` and its two refusals, worded as Go does.
pub(crate) fn parse_uint31(raw: &str) -> Result<u32, String> {
    let invalid = |why: &str| format!("strconv.ParseUint: parsing {}: {why}", go_quote(raw));
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid("invalid syntax"));
    }
    // Digits only: out of range is the only way left to fail.
    let mut value: u32 = 0;
    for digit in raw.bytes() {
        value = value
            .checked_mul(10)
            .and_then(|v| v.checked_add(u32::from(digit - b'0')))
            .filter(|v| *v <= MAX_NUMBER)
            .ok_or_else(|| invalid("value out of range"))?;
    }
    Ok(value)
}

/// `strconv.Quote` for the part of a value worth quoting back: at most
/// [`MAX_QUOTED`] characters (then `...`), `"` and `\` escaped, a control
/// character written as Go does (`\n`, `\t`, `\x07`), everything else as it is.
pub(crate) fn go_quote(raw: &str) -> String {
    let mut out = String::from('"');
    for (shown, c) in raw.chars().enumerate() {
        if shown == MAX_QUOTED {
            out.push_str("...");
            break;
        }
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                let n = u32::from(c);
                if n < 0x100 {
                    out.push_str(&format!("\\x{n:02x}"));
                } else {
                    out.push_str(&format!("\\u{n:04x}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use axum::http::Uri;

    use super::*;

    fn read(query: &str) -> Result<PathsQuery, String> {
        PathsQuery::read(&Query::of(&format!("/api/paths?{query}").parse::<Uri>().unwrap()).unwrap())
    }

    #[test]
    fn no_query_is_the_first_page_of_a_hundred() {
        let q = read("").unwrap();
        assert_eq!((q.items_per_page, q.page, q.name), (DEFAULT_ITEMS_PER_PAGE, 0, None));
        assert_eq!(read("itemsPerPage=&page=").unwrap().items_per_page, DEFAULT_ITEMS_PER_PAGE, "empty is the default");
    }

    #[test]
    fn the_refusals_are_the_words_go_wrote_on_the_binary() {
        let words = |q| read(q).unwrap_err();
        assert_eq!(words("itemsPerPage=abc"), r#"strconv.ParseUint: parsing "abc": invalid syntax"#);
        assert_eq!(words("itemsPerPage=-1"), r#"strconv.ParseUint: parsing "-1": invalid syntax"#);
        assert_eq!(words("itemsPerPage=%2B5"), r#"strconv.ParseUint: parsing "+5": invalid syntax"#);
        assert_eq!(words("itemsPerPage=1_0"), r#"strconv.ParseUint: parsing "1_0": invalid syntax"#);
        assert_eq!(words("page=abc"), r#"strconv.ParseUint: parsing "abc": invalid syntax"#);
        assert_eq!(words("page=-1"), r#"strconv.ParseUint: parsing "-1": invalid syntax"#);
        assert_eq!(words("page=2147483648"), r#"strconv.ParseUint: parsing "2147483648": value out of range"#);
        assert_eq!(words("itemsPerPage=4294967296"), r#"strconv.ParseUint: parsing "4294967296": value out of range"#);
        assert_eq!(words("itemsPerPage=0"), "invalid items per page");
        // Syntax is judged before range.
        assert_eq!(
            words("page=99999999999999999999x"),
            r#"strconv.ParseUint: parsing "99999999999999999999x": invalid syntax"#
        );
        assert_eq!(
            words("page=99999999999999999999"),
            r#"strconv.ParseUint: parsing "99999999999999999999": value out of range"#
        );
    }

    #[test]
    fn the_largest_page_is_refused_over_a_thousand_and_the_largest_number_is_read() {
        assert_eq!(read("itemsPerPage=1000").unwrap().items_per_page, 1000);
        assert!(read("itemsPerPage=1001").unwrap_err().contains("over 1000"));
        assert_eq!(read("page=2147483647").unwrap().page, 2_147_483_647);
        assert_eq!(read("page=007").unwrap().page, 7, "leading zeros are digits");
    }

    #[test]
    fn a_refused_value_is_quoted_short_and_escaped() {
        let long = "x".repeat(500);
        let said = read(&format!("page={long}")).unwrap_err();
        assert!(said.len() < 140, "{said}");
        assert!(said.contains("...\": invalid syntax"), "{said}");
        let said = read("page=%22%5C%0A%07%C3%A9").unwrap_err();
        assert_eq!(said, "strconv.ParseUint: parsing \"\\\"\\\\\\n\\x07é\": invalid syntax");
    }

    #[test]
    fn the_window_cuts_as_mediamtx_does() {
        let q = |page, items_per_page| PathsQuery { items_per_page, page, name: None };
        assert_eq!(q(0, 100).window(0), (0..0, 0), "no item, no page");
        assert_eq!(q(0, 2).window(8), (0..2, 4));
        assert_eq!(q(1, 2).window(8), (2..4, 4));
        assert_eq!(q(3, 2).window(7), (6..7, 4));
        assert_eq!(q(99, 2).window(8), (8..8, 4), "past the end is empty, not an error");
        assert_eq!(q(usize::MAX, 1000).window(3), (3..3, 1));
    }
}
