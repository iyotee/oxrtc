//! The harness of the `control_query` fuzz target (F21C1): the query string of
//! a `/api/v1` list request.

use axum::http::{StatusCode, Uri};

use crate::control_v1::page::{Invalid, MAX_PER_PAGE, Page};
use crate::routes::Query;

/// A query string (any bytes, read as the text after the `?` of a request
/// target): when the request line parses and the query is within the API's
/// bounds, `page` and `per_page` either read within their bounds (`per_page`
/// 1 to 1,000, never clamped) and cut a list of any length into at most
/// `per_page` consecutive items starting where the page says, or are refused
/// naming the one parameter that was wrong and never the value given.
pub fn control_query(data: &[u8]) -> Result<(), String> {
    let Ok(text) = std::str::from_utf8(data) else { return Ok(()) };
    let Ok(uri) = format!("/api/v1/streams?{text}").parse::<Uri>() else { return Ok(()) };
    let Ok(query) = Query::of(&uri) else { return Ok(()) };
    match Page::parse(&query) {
        Ok(page) => {
            if page.per_page == 0 || page.per_page > MAX_PER_PAGE {
                return Err(format!("per_page {} accepted", page.per_page));
            }
            let len = data.len().saturating_mul(37);
            let items: Vec<usize> = (0..len).collect();
            let (slice, listing) = page.slice(&items);
            if slice.len() > page.per_page {
                return Err(format!("{} items on a page of {}", slice.len(), page.per_page));
            }
            if listing.item_count != len || (len > 0 && listing.page_count == 0) {
                return Err(format!("{} items counted as {}, {} pages", len, listing.item_count, listing.page_count));
            }
            if listing.page_count != len.div_ceil(page.per_page) {
                return Err(format!("{} pages for {len} items of {}", listing.page_count, page.per_page));
            }
            let start = page.page.saturating_mul(page.per_page).min(len);
            if slice.first().is_some_and(|first| *first != start)
                || slice.windows(2).any(|w| w.first().zip(w.last()).is_some_and(|(a, b)| *b != *a + 1))
            {
                return Err(format!(
                    "the page {} of {} does not start at {start} or is not consecutive",
                    page.page, page.per_page
                ));
            }
        }
        Err(Invalid(name)) => {
            if name != "page" && name != "per_page" {
                return Err(format!("a refusal naming {name:?}"));
            }
            let response = Page::of(&query).err().ok_or("parse refused and of accepted")?;
            if response.status() != StatusCode::BAD_REQUEST {
                return Err(format!("a refusal answered {}", response.status()));
            }
            let said = Invalid(name).to_string();
            if said != format!("{name} is invalid") {
                return Err(format!("a refusal that says {said:?}"));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use proptest::prelude::*;

    use super::control_query;

    fn cases() -> u32 {
        std::env::var("PROPTEST_CASES").ok().and_then(|n| n.parse().ok()).unwrap_or(512)
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(cases()))]

        /// Any bytes as a query string.
        #[test]
        fn control_query_random_bytes(data in prop::collection::vec(any::<u8>(), 0..200)) {
            prop_assert_eq!(control_query(&data), Ok(()));
        }

        /// Queries as a client writes them, numbers on and past each bound.
        #[test]
        fn control_query_as_written(
            page in prop_oneof!["[0-9]{1,6}", "[0-9]{20,25}", "-[0-9]{1,3}", "[a-z%]{0,4}"],
            per_page in prop_oneof!["[0-9]{1,5}", "1000", "1001", "0", "[0-9]{20,25}", "[a-z%]{0,4}"],
            extra in "[ -~]{0,20}",
        ) {
            let data = format!("page={page}&per_page={per_page}&{extra}");
            prop_assert_eq!(control_query(data.as_bytes()), Ok(()));
        }
    }

    /// The committed seeds of the `control_query` fuzz target pass.
    #[test]
    fn control_query_seeds_pass() {
        let seeds = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/control_query");
        let mut replayed = 0;
        for entry in std::fs::read_dir(&seeds).unwrap() {
            let data = std::fs::read(entry.unwrap().path()).unwrap();
            assert_eq!(control_query(&data), Ok(()));
            replayed += 1;
        }
        assert!(replayed >= 4, "only {replayed} seeds under {}", seeds.display());
    }
}
