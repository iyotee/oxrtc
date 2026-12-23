//! The harness of the `paths_query` fuzz target (N-PATHS-REGEX PA1): the query
//! string of `GET /api/paths`.

use axum::http::Uri;

use crate::paths_query::{MAX_ITEMS_PER_PAGE, PathsQuery};
use crate::routes::Query;

/// A query string (any bytes, read as the text after the `?` of a request
/// target): when the request line parses and the query is within the API's
/// bounds, `itemsPerPage` and `page` either read - `itemsPerPage` 1 to 1,000,
/// never clamped - and cut a list of any length into at most `itemsPerPage`
/// consecutive items that start where the page says (never past the end of
/// the list), with the page count MediaMTX counts (0 for an empty list); or
/// they are refused in one short line of printable text that begins with Go's
/// words and quotes at most 64 characters of what was sent.
pub fn paths_query(data: &[u8]) -> Result<(), String> {
    let Ok(text) = std::str::from_utf8(data) else { return Ok(()) };
    let Ok(uri) = format!("/api/paths?{text}").parse::<Uri>() else { return Ok(()) };
    let Ok(query) = Query::of(&uri) else { return Ok(()) };
    match PathsQuery::read(&query) {
        Ok(read) => {
            if read.items_per_page == 0 || read.items_per_page > MAX_ITEMS_PER_PAGE {
                return Err(format!("itemsPerPage {} accepted", read.items_per_page));
            }
            for len in [0, 1, data.len().saturating_mul(37)] {
                let (window, page_count) = read.window(len);
                if window.start > window.end || window.end > len {
                    return Err(format!("the window {window:?} of {len} items"));
                }
                if window.len() > read.items_per_page {
                    return Err(format!("{} items on a page of {}", window.len(), read.items_per_page));
                }
                if page_count != len.div_ceil(read.items_per_page) {
                    return Err(format!("{page_count} pages for {len} items of {}", read.items_per_page));
                }
                let first = read.page.saturating_mul(read.items_per_page).min(len);
                if window.start != first {
                    return Err(format!("page {} starts at {} not {first}", read.page, window.start));
                }
            }
        }
        Err(said) => {
            let known = said.starts_with("strconv.ParseUint: parsing \"")
                || said == "invalid items per page"
                || said.starts_with("items per page is over ");
            if !known {
                return Err(format!("a refusal that says {said:?}"));
            }
            if said.len() > 160 || said.chars().any(char::is_control) {
                return Err(format!("a refusal that is long or not one line of text: {said:?}"));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use proptest::prelude::*;

    use super::paths_query;

    fn cases() -> u32 {
        std::env::var("PROPTEST_CASES").ok().and_then(|n| n.parse().ok()).unwrap_or(512)
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(cases()))]

        /// Any bytes as a query string.
        #[test]
        fn paths_query_random_bytes(data in prop::collection::vec(any::<u8>(), 0..200)) {
            prop_assert_eq!(paths_query(&data), Ok(()));
        }

        /// Queries as a client writes them, numbers on and past each bound.
        #[test]
        fn paths_query_as_written(
            page in prop_oneof!["[0-9]{1,6}", "[0-9]{9,12}", "[0-9]{20,25}", "-[0-9]{1,3}", "[a-z%0-9]{0,70}"],
            per_page in prop_oneof!["[0-9]{1,5}", "1000", "1001", "0", "[0-9]{20,25}", "[a-z%+_ ]{0,4}"],
            name in "[ -~]{0,20}",
        ) {
            let data = format!("itemsPerPage={per_page}&page={page}&name={name}");
            prop_assert_eq!(paths_query(data.as_bytes()), Ok(()));
        }
    }

    /// The committed seeds of the `paths_query` fuzz target pass.
    #[test]
    fn paths_query_seeds_pass() {
        let seeds = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/paths_query");
        let mut replayed = 0;
        for entry in std::fs::read_dir(&seeds).unwrap() {
            let data = std::fs::read(entry.unwrap().path()).unwrap();
            assert_eq!(paths_query(&data), Ok(()));
            replayed += 1;
        }
        assert!(replayed >= 8, "only {replayed} seeds under {}", seeds.display());
    }
}
