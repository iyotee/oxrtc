//! Pagination of every v1 list, as MediaMTX's own (`internal/api/paginate.go`):
//! `page` 0-based, `per_page` defaulting to and capped lower than MediaMTX's
//! (100 default, 1000 at most, where MediaMTX takes up to `2^31-1`: a list of
//! streams or sessions here is read by a script, not rendered a page at a
//! time, and an unbounded `per_page` is an easy way to make one request cost
//! what listing everything costs).

use axum::http::StatusCode;
use serde::Serialize;

use crate::routes::Query;

/// `per_page` with no query value.
pub(crate) const DEFAULT_PER_PAGE: usize = 100;
/// Largest `per_page` accepted; a larger one is refused, not clamped (a
/// client that depends on a wider page must know its request was not
/// answered the way it asked).
pub(crate) const MAX_PER_PAGE: usize = 1000;

/// A validated `page` and `per_page`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Page {
    pub(crate) page: usize,
    pub(crate) per_page: usize,
}

/// A refused parameter: only its name, never the value it was given (a
/// refusal that echoed the value would reflect whatever a caller sent into a
/// log or a page).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Invalid(pub(crate) &'static str);

impl std::fmt::Display for Invalid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} is invalid", self.0)
    }
}

impl Page {
    /// Reads `page` and `per_page` from the query; a refusal names the
    /// parameter, not the value (MediaMTX answers the same `400` either way).
    pub(crate) fn of(query: &Query) -> Result<Self, super::V1Error> {
        Self::parse(query).map_err(|invalid| super::fail(StatusCode::BAD_REQUEST, invalid.to_string()))
    }

    /// [`Self::of`] without the answer: the parameter that was refused.
    pub(crate) fn parse(query: &Query) -> Result<Self, Invalid> {
        let page = number(query, "page", 0, usize::MAX)?;
        let per_page = match query.first("per_page") {
            None => DEFAULT_PER_PAGE,
            Some(_) => number(query, "per_page", 1, MAX_PER_PAGE)?,
        };
        Ok(Self { page, per_page })
    }

    /// The slice of `items` this page holds, and the listing's own fields
    /// (`item_count`, `page_count`), MediaMTX's names.
    pub(crate) fn slice<'a, T>(&self, items: &'a [T]) -> (&'a [T], Listing) {
        let item_count = items.len();
        let page_count = item_count.div_ceil(self.per_page);
        let start = self.page.saturating_mul(self.per_page).min(item_count);
        let end = start.saturating_add(self.per_page).min(item_count);
        (items.get(start..end).unwrap_or_default(), Listing { page_count, item_count })
    }
}

/// What every v1 list answer carries beside its items.
#[derive(Debug, Serialize)]
pub(crate) struct Listing {
    pub(crate) page_count: usize,
    pub(crate) item_count: usize,
}

fn number(query: &Query, name: &'static str, min: usize, max: usize) -> Result<usize, Invalid> {
    let Some(raw) = query.first(name) else { return Ok(min) };
    raw.parse::<usize>().ok().filter(|v| *v >= min && *v <= max).ok_or(Invalid(name))
}

#[cfg(test)]
mod tests {
    use axum::http::Uri;

    use super::*;

    fn query(raw: &str) -> Query {
        Query::of(&raw.parse::<Uri>().unwrap()).unwrap()
    }

    #[test]
    fn defaults_are_page_zero_and_100_a_page() {
        let page = Page::of(&query("/x")).unwrap();
        assert_eq!(page, Page { page: 0, per_page: DEFAULT_PER_PAGE });
    }

    #[test]
    fn per_page_1001_is_refused_not_clamped() {
        assert!(Page::of(&query("/x?per_page=1001")).is_err());
        assert!(Page::of(&query("/x?per_page=1000")).is_ok());
        assert!(Page::of(&query("/x?per_page=0")).is_err(), "0 a page would never end");
    }

    #[test]
    fn a_page_past_the_end_is_an_empty_slice_not_an_error() {
        let items = [1, 2, 3];
        let page = Page { page: 5, per_page: 10 };
        let (slice, listing) = page.slice(&items);
        assert!(slice.is_empty());
        assert_eq!((listing.item_count, listing.page_count), (3, 1));
    }

    /// As MediaMTX's `paginate.go` and `GET /api/paths`: no item, no page.
    #[test]
    fn an_empty_list_has_no_page() {
        let (slice, listing) = Page { page: 0, per_page: 10 }.slice::<u8>(&[]);
        assert!(slice.is_empty());
        assert_eq!((listing.item_count, listing.page_count), (0, 0));
    }

    #[test]
    fn ten_thousand_items_paginate_in_order() {
        let items: Vec<u32> = (0..10_000).collect();
        let page = Page { page: 3, per_page: 25 };
        let (slice, listing) = page.slice(&items);
        assert_eq!(slice, &items[75..100]);
        assert_eq!(listing.page_count, 400);
    }

    #[test]
    fn a_malformed_value_names_the_parameter_and_never_the_value() {
        let err = Page::parse(&query("/x?page=-1")).unwrap_err();
        assert_eq!(err, Invalid("page"));
        assert_eq!(err.to_string(), "page is invalid");
        let response = Page::of(&query("/x?per_page=abc")).unwrap_err();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
}
