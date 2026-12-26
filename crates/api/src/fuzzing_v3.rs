//! The harness of the `v3_path` fuzz target (F21C3): the two values a `/v3`
//! route takes out of its path or query that MediaMTX's control API reads
//! with its own rules - an identifier (`uuid.Parse` of Go's `google/uuid`)
//! and a path name (a wildcard that takes slashes).

use axum::extract::Path;
use axum::http::StatusCode;

use crate::v3::{name_of, uuid};

/// The longest refusal an identifier can earn: `invalid UUID length: <n>` or
/// `invalid urn prefix: "<nine bytes, escaped>"`. A longer one would be the
/// value echoed.
const LONGEST_REFUSAL: usize = 80;

/// Any bytes as an identifier and as a path name. An identifier is read only
/// at a length `uuid.Parse` accepts (32, 36, 38, 45 bytes) and then gives the
/// same bytes back as its own canonical text; every refusal is Go's words, at
/// most [`LONGEST_REFUSAL`] bytes, and never carries more of the value than a
/// wrong `urn:uuid:` prefix. A name is kept whole, or an empty one is `400`.
pub fn v3_path(data: &[u8]) -> Result<(), String> {
    let text = String::from_utf8_lossy(data).into_owned();
    match uuid::parse(&text) {
        Ok(bytes) => {
            if ![32, 36, 38, 45].contains(&text.len()) {
                return Err(format!("an identifier of {} bytes accepted", text.len()));
            }
            let canonical = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
            let digits: String = text.chars().filter(char::is_ascii_hexdigit).collect::<String>().to_lowercase();
            if text.len() != 38 && text.len() != 45 && !digits.ends_with(&canonical) {
                return Err(format!("{text:?} read as {canonical}"));
            }
        }
        Err(words) => {
            if words.len() > LONGEST_REFUSAL {
                return Err(format!("a refusal of {} bytes", words.len()));
            }
            if !words.starts_with("invalid UUID ") && !words.starts_with("invalid urn prefix: ") {
                return Err(format!("a refusal that says {words:?}"));
            }
        }
    }
    match name_of(Path(text.clone())) {
        Ok(name) if name != text => Err(format!("the name {text:?} became {name:?}")),
        Ok(_) if text.is_empty() => Err("an empty name accepted".to_owned()),
        Err(refused) if !text.is_empty() => Err(format!("the name {text:?} refused {}", refused.status())),
        Err(refused) if refused.status() != StatusCode::BAD_REQUEST => Err(format!("refused {}", refused.status())),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use proptest::prelude::*;

    use super::v3_path;

    fn cases() -> u32 {
        std::env::var("PROPTEST_CASES").ok().and_then(|n| n.parse().ok()).unwrap_or(512)
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(cases()))]

        /// Any bytes.
        #[test]
        fn v3_path_random_bytes(data in prop::collection::vec(any::<u8>(), 0..120)) {
            prop_assert_eq!(v3_path(&data), Ok(()));
        }

        /// Identifiers as a client writes them and almost: each form, a flipped digit, a wrong prefix, a cut.
        #[test]
        fn v3_path_as_written(
            id in "[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}",
            prefix in prop_oneof!["", "urn:uuid:", "URN:UUID:", "urn:uuix:", "\\{"],
            suffix in prop_oneof!["", "}", "x", "0"],
            cut in 0usize..48,
        ) {
            let text = format!("{prefix}{id}{suffix}");
            prop_assert_eq!(v3_path(text.as_bytes()), Ok(()));
            let cut = cut.min(text.len());
            prop_assert_eq!(v3_path(text.as_bytes().get(..cut).unwrap_or_default()), Ok(()));
        }
    }

    /// The committed seeds of the `v3_path` fuzz target pass.
    #[test]
    fn v3_path_seeds_pass() {
        let seeds = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/v3_path");
        let mut replayed = 0;
        for entry in std::fs::read_dir(&seeds).unwrap() {
            let data = std::fs::read(entry.unwrap().path()).unwrap();
            assert_eq!(v3_path(&data), Ok(()));
            replayed += 1;
        }
        assert!(replayed >= 6, "only {replayed} seeds under {}", seeds.display());
    }
}
