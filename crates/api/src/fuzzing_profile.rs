//! The harness of the `pprof_query` fuzz target (F21D2): the query of a
//! profile capture (`seconds`, `format`) under any longest capture.

use axum::http::{StatusCode, Uri};

use crate::debug_query::{self, DEFAULT_SECONDS};
use crate::routes::Query;

/// The first byte is `profiling.max_seconds` (read as 1 to 60), the rest the
/// text after the `?` of a request target. When the request line parses and
/// the query is within the API's bounds, a capture is never longer than the
/// longest and never zero seconds, `seconds` that is a whole number from 1 to
/// the longest is read as written (no clamping), `0` or no `seconds` is the
/// default cut to the longest, anything else is a `400` that says one fixed
/// sentence and never the value given, and `format` is one of three words or
/// a `400`.
pub fn pprof_query(data: &[u8]) -> Result<(), String> {
    let Some((&first, rest)) = data.split_first() else { return Ok(()) };
    let longest = u64::from(first % 60) + 1;
    let Ok(text) = std::str::from_utf8(rest) else { return Ok(()) };
    let Ok(uri) = format!("/api/v1/profile?{text}").parse::<Uri>() else { return Ok(()) };
    let Ok(query) = Query::of(&uri) else { return Ok(()) };
    let seconds = query.pairs().find(|(key, _)| *key == "seconds").map(|(_, value)| value);
    let expected: Result<u64, ()> = match seconds {
        None | Some("") => Ok(DEFAULT_SECONDS.min(longest)),
        Some(text) if text.len() <= 9 && text.bytes().all(|b| b.is_ascii_digit()) => match text.parse::<u64>() {
            Ok(0) => Ok(DEFAULT_SECONDS.min(longest)),
            Ok(n) if n <= longest => Ok(n),
            _ => Err(()),
        },
        Some(_) => Err(()),
    };
    let wanted_format = query.pairs().find(|(key, _)| *key == "format").map(|(_, value)| value);
    let format_ok = matches!(wanted_format, None | Some("" | "pprof" | "folded" | "top"));
    match debug_query::parse(query.pairs(), longest, true) {
        Ok(capture) => {
            if capture.seconds == 0 || capture.seconds > longest {
                return Err(format!("{} seconds accepted under a longest of {longest}", capture.seconds));
            }
            if expected != Ok(capture.seconds) || !format_ok {
                return Err(format!("{text:?} under {longest}: accepted as {capture:?}, expected {expected:?}"));
            }
        }
        Err(refused) => {
            if refused.status() != StatusCode::BAD_REQUEST {
                return Err(format!("a refusal answered {}", refused.status()));
            }
            if expected.is_ok() && format_ok {
                return Err(format!("{text:?} under {longest}: refused ({}), expected {expected:?}", refused.0));
            }
            if text.len() >= 4 && refused.0.contains(text) {
                return Err(format!("the refusal quotes the input: {}", refused.0));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use proptest::prelude::*;

    use super::pprof_query;

    fn cases() -> u32 {
        std::env::var("PROPTEST_CASES").ok().and_then(|n| n.parse().ok()).unwrap_or(512)
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(cases()))]

        /// Any bytes: a longest, then a query string.
        #[test]
        fn pprof_query_random_bytes(data in prop::collection::vec(any::<u8>(), 0..200)) {
            prop_assert_eq!(pprof_query(&data), Ok(()));
        }

        /// Queries as a client writes them, numbers on and past each bound.
        #[test]
        fn pprof_query_as_written(
            longest in 0u8..255,
            seconds in prop_oneof!["[0-9]{1,3}", "[0-9]{9,12}", "-[0-9]{1,3}", "[a-z%.+]{0,4}", Just(String::new())],
            format in prop_oneof!["pprof", "folded", "top", "svg", "", "[a-z]{0,6}"],
            extra in "[ -~]{0,20}",
        ) {
            let mut data = vec![longest];
            data.extend(format!("seconds={seconds}&format={format}&{extra}").bytes());
            prop_assert_eq!(pprof_query(&data), Ok(()));
        }
    }

    /// The committed seeds of the `pprof_query` fuzz target pass.
    #[test]
    fn pprof_query_seeds_pass() {
        let seeds = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/pprof_query");
        let mut replayed = 0;
        for entry in std::fs::read_dir(&seeds).unwrap() {
            let data = std::fs::read(entry.unwrap().path()).unwrap();
            assert_eq!(pprof_query(&data), Ok(()));
            replayed += 1;
        }
        assert!(replayed >= 4, "only {replayed} seeds under {}", seeds.display());
    }
}
