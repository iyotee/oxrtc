//! The harness of the `origins` fuzz target (D59): `api.origin`'s and
//! `api.frame_ancestors`' entries and a page's `Origin` header.

use axum::http::{HeaderMap, HeaderValue, header};

use crate::origins::{Framing, Origin, OriginPolicy};

/// Entries of the file (lines before the first NUL) and a page's `Origin`
/// (the bytes after it): an entry read is written back no longer than it was
/// and read again the same; a policy's `frame-ancestors` directive is
/// printable ASCII naming only `'self'`, `*` or origins (no quote but
/// `'self'`'s, no `;` or `,`); a page let in by the list is echoed with its
/// own bytes, is let in by the policy too, and names an origin with nothing
/// after it; a page that writes exactly an entry the list holds (no wildcard)
/// is let in; a `*` within a name of an entry's host never matches across
/// a dot (MediaMTX's does): without `*.`, a page it takes has as many names.
pub fn origins(data: &[u8]) -> Result<(), String> {
    let (list, page) = match data.iter().position(|b| *b == 0) {
        Some(at) => (data.get(..at).unwrap_or_default(), data.get(at + 1..).unwrap_or_default()),
        None => (data, &[][..]),
    };
    let list = String::from_utf8_lossy(list);
    let entries: Vec<&str> = list.split('\n').collect();
    let mut parsed = Vec::new();
    for entry in &entries {
        let Ok(origin) = Origin::parse(entry.trim()) else { continue };
        let written = origin.to_string();
        if written.len() > entry.trim().len() {
            return Err(format!("{entry:?} written longer: {written:?}"));
        }
        if Origin::parse(&written).as_ref() != Ok(&origin) {
            return Err(format!("{entry:?} written {written:?} does not read back the same"));
        }
        parsed.push((origin, written));
    }
    if let Some(page) = std::str::from_utf8(page).ok().and_then(|text| Origin::parse(text).ok())
        && !page.to_string().contains('*')
    {
        for (origin, written) in &parsed {
            let names =
                |text: &str| text.split_once("://").map(|(_, a)| a.split(':').next().unwrap_or(a).split('.').count());
            let whole_host = written.split_once("://").is_some_and(|(_, a)| a == "*" || a.starts_with("*:"));
            if origin.takes(&page)
                && !written.contains("://*.")
                && !whole_host
                && names(written) != names(&page.to_string())
            {
                return Err(format!("{written:?} took {page} across a dot"));
            }
        }
    }
    if let Ok(framing) = Framing::from_list(entries.iter().copied()) {
        let directive = framing.directive();
        let mut words = directive.split(' ');
        if words.next() != Some("frame-ancestors") {
            return Err(format!("a directive of another name: {directive:?}"));
        }
        for word in words {
            let source = word == "'self'"
                || word == "*"
                || (word.contains("://")
                    && word
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':' | b'/' | b'*' | b'+')));
            if !source {
                return Err(format!("a directive naming {word:?}: {directive:?}"));
            }
        }
    }
    let Ok(policy) = OriginPolicy::from_list(entries.iter().copied()) else { return Ok(()) };
    let Ok(value) = HeaderValue::from_bytes(page) else { return Ok(()) };
    let mut headers = HeaderMap::new();
    headers.insert(header::HOST, HeaderValue::from_static("127.0.0.1:1984"));
    headers.insert(header::ORIGIN, value);
    match &policy {
        OriginPolicy::Any if !policy.allows(&headers) => return Err("\"*\" refused a page".into()),
        OriginPolicy::Listed(_) => {
            let text = String::from_utf8_lossy(page);
            match policy.listed(&headers) {
                Some(echoed) => {
                    if echoed.as_bytes() != page {
                        return Err(format!("{text:?} echoed as {echoed:?}"));
                    }
                    if !policy.allows(&headers) {
                        return Err(format!("{text:?} listed but not let in"));
                    }
                    let authority = text.split_once("://").map(|(_, a)| a).unwrap_or_default();
                    if authority.is_empty() || authority.contains(['/', '@', '?', '#', '*', ' ']) {
                        return Err(format!("{text:?} listed though it names no plain origin"));
                    }
                }
                None => {
                    let exact =
                        parsed.iter().any(|(_, written)| !written.contains('*') && text.eq_ignore_ascii_case(written));
                    if exact {
                        return Err(format!("{text:?} is an entry of the list and was not let in"));
                    }
                }
            }
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use proptest::prelude::*;

    use super::origins;

    fn cases() -> u32 {
        std::env::var("PROPTEST_CASES").ok().and_then(|n| n.parse().ok()).unwrap_or(512)
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(cases()))]

        /// Any bytes: entries, a NUL, a page's `Origin`.
        #[test]
        fn origins_random_bytes(data in prop::collection::vec(any::<u8>(), 0..300)) {
            prop_assert_eq!(origins(&data), Ok(()));
        }

        /// Entries and pages as operators and browsers write them, and as an
        /// attacker would.
        #[test]
        fn origins_as_written(
            entries in prop::collection::vec(prop_oneof![
                "(http|https|HTTP)://(\\*\\.)?[a-z0-9-]{1,8}(\\.[a-z]{1,4}){0,2}(:[0-9]{1,5})?",
                "https?://(\\*\\.)?[a-z0-9_*-]{1,6}(\\.[a-z0-9*]{1,4}){0,3}(:[0-9]{1,5})?",
                "https?://\\*(:[0-9]{1,5})?",
                "https?://\\[[0-9a-f:]{2,12}\\](:[0-9]{1,5})?",
                "\\*",
                "[ -~]{0,30}",
            ], 0..6),
            page in prop_oneof![
                "(http|https)://[a-z0-9-]{1,8}(\\.[a-z]{1,4}){0,2}(:[0-9]{1,5})?",
                "https?://[a-z0-9_-]{1,6}(\\.[a-z0-9]{1,4}){0,4}(:[0-9]{1,5})?",
                "(http|https)://[a-z0-9-]{1,8}\\.[a-z]{1,4}(/|@|\\?|#)[ -~]{0,8}",
                "null",
                "[ -~]{0,30}",
            ],
        ) {
            // Each page also tried as one of the entries, written as listed.
            let mut entries = entries;
            entries.push(page.clone());
            let data = format!("{}\0{page}", entries.join("\n"));
            prop_assert_eq!(origins(data.as_bytes()), Ok(()));
        }
    }

    /// The committed seeds of the `origins` fuzz target pass.
    #[test]
    fn origins_seeds_pass() {
        let seeds = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/origins");
        let mut replayed = 0;
        for entry in std::fs::read_dir(&seeds).unwrap() {
            let data = std::fs::read(entry.unwrap().path()).unwrap();
            assert_eq!(origins(&data), Ok(()));
            replayed += 1;
        }
        assert!(replayed >= 3, "only {replayed} seeds under {}", seeds.display());
    }
}
