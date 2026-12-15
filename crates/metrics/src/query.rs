//! The query string of a scrape: MediaMTX's `type=` and filters.
//!
//! Read the way Go's `url.ParseQuery` and gin's `Query` read it (the first
//! value of a key, `+` as a space, a pair with a bad escape dropped, an empty
//! value as no value), with bounds MediaMTX does not have: a query of more
//! than [`MAX_QUERY`] bytes, more than [`MAX_PAIRS`] pairs or a value of more
//! than [`MAX_VALUE`] bytes is refused, naming the key and never the value.

use crate::compat::Section;

/// Bytes of a query string.
pub const MAX_QUERY: usize = 4096;
/// Pairs of a query string.
pub const MAX_PAIRS: usize = 64;
/// Bytes of one filter's value.
pub const MAX_VALUE: usize = 256;

/// Why a query was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum QueryError {
    /// More than [`MAX_QUERY`] bytes.
    #[error("the query is longer than {MAX_QUERY} bytes")]
    TooLong,
    /// More than [`MAX_PAIRS`] pairs.
    #[error("the query has more than {MAX_PAIRS} pairs")]
    TooManyPairs,
    /// A filter's value is longer than [`MAX_VALUE`] bytes (the key).
    #[error("the value of `{0}` is longer than {MAX_VALUE} bytes")]
    ValueTooLong(&'static str),
}

/// What `type=` asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TypeFilter {
    /// No `type`: everything.
    Any,
    /// One section.
    Only(Section),
    /// A `type` that names nothing: MediaMTX answers an empty page.
    Nothing,
}

/// A scrape's `type=` and filters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query {
    /// `type=`.
    pub kind: TypeFilter,
    filters: [Option<String>; Section::ALL.len()],
}

impl Default for Query {
    fn default() -> Self {
        Self { kind: TypeFilter::Any, filters: std::array::from_fn(|_| None) }
    }
}

impl Query {
    /// Reads `raw` (what follows the `?`, without it).
    ///
    /// # Errors
    ///
    /// [`QueryError`] when a bound is exceeded.
    pub fn parse(raw: &str) -> Result<Self, QueryError> {
        if raw.len() > MAX_QUERY {
            return Err(QueryError::TooLong);
        }
        let mut query = Self::default();
        let mut seen_type = false;
        for (n, pair) in raw.split('&').filter(|p| !p.is_empty()).enumerate() {
            if n >= MAX_PAIRS {
                return Err(QueryError::TooManyPairs);
            }
            // Go refuses a pair with a `;`; so does this.
            if pair.contains(';') {
                continue;
            }
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            let (Some(key), Some(value)) = (unescape(key), unescape(value)) else {
                continue;
            };
            if key == "type" {
                if !seen_type && !value.is_empty() {
                    query.kind = Section::from_type_name(&value).map_or(TypeFilter::Nothing, TypeFilter::Only);
                }
                seen_type = true;
                continue;
            }
            let Some((at, section)) = Section::ALL.iter().enumerate().find(|(_, s)| s.filter_name() == key) else {
                continue;
            };
            if value.len() > MAX_VALUE {
                return Err(QueryError::ValueTooLong(section.filter_name()));
            }
            if let Some(slot) = query.filters.get_mut(at)
                && slot.is_none()
                && !value.is_empty()
            {
                *slot = Some(value);
            }
        }
        Ok(query)
    }

    /// The filter of `section` (`path=` for `Paths`...), when set.
    #[must_use]
    pub fn filter(&self, section: Section) -> Option<&str> {
        let at = Section::ALL.iter().position(|s| *s == section)?;
        self.filters.get(at)?.as_deref()
    }

    /// Whether any filter is set (MediaMTX's `anyFilterActive`).
    #[must_use]
    pub fn any_filter(&self) -> bool {
        self.filters.iter().any(Option::is_some)
    }

    /// Whether the scrape asked for less than the whole page: oxrtc's own
    /// families are left out of such a page, as MediaMTX has none.
    #[must_use]
    pub fn is_filtered(&self) -> bool {
        self.kind != TypeFilter::Any || self.any_filter()
    }

    /// The query as a key for the scrape cache: equal queries, equal keys.
    #[must_use]
    pub fn cache_key(&self) -> String {
        let mut key = format!("{:?}", self.kind);
        for (section, value) in Section::ALL.iter().zip(&self.filters) {
            if let Some(v) = value {
                key.push('|');
                key.push_str(section.filter_name());
                key.push('=');
                key.push_str(v);
            }
        }
        key
    }
}

/// `%XX` and `+` decoded; `None` for a bad escape (the pair is dropped).
fn unescape(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        match b {
            b'+' => out.push(b' '),
            b'%' => {
                let hi = hex(*bytes.get(i + 1)?)?;
                let lo = hex(*bytes.get(i + 2)?)?;
                out.push(hi << 4 | lo);
                i += 2;
            }
            other => out.push(other),
        }
        i += 1;
    }
    Some(String::from_utf8_lossy(&out).into_owned())
}

const fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
#[path = "query_tests.rs"]
mod tests;
