//! The harness of the fuzz target `playback_query` (`fuzz/`) and of its
//! property tests: any query of `list` and `get`.

use std::time::Duration;

use crate::answer::{error_json, list_json};
use crate::catalog::Span;
use crate::query::{MAX_ECHO, MAX_PAIRS, Params, recordable};
use crate::time::WallTime;

/// A value quoted twice by an error, each byte written in four.
const MAX_ERROR: usize = 10 * MAX_ECHO;

/// Reads `data` as the query of a `list` and of a `get`, and says which
/// invariant does not hold.
pub fn playback_query(data: &[u8]) -> Result<(), String> {
    let query = String::from_utf8_lossy(data);
    let params = match Params::parse(&query) {
        Ok(params) => params,
        Err(why) => return ensure(query.split('&').count() > MAX_PAIRS, &format!("refused: {why}")),
    };
    let name = match params.name() {
        Ok(name) => {
            ensure(!name.is_empty(), "an empty name was taken")?;
            ensure(!name.split('/').any(|part| part == "." || part == ".."), "a dot segment was taken")?;
            ensure(name.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-/.".contains(&b)), "a byte of no name")?;
            name
        }
        Err(why) => {
            error(&why)?;
            "cam".to_owned()
        }
    };
    if recordable(&name) {
        let bad = name.contains(['\\', '?', '#']) || name.chars().any(char::is_control);
        ensure(
            (1..=256).contains(&name.len()) && !bad && !name.starts_with('/') && !name.ends_with('/'),
            "a name of no stream would reach the catalog",
        )?;
    }
    match params.page() {
        Ok(page) => ensure(page.limit != Some(0), "a page of nothing")?,
        Err(why) => error(&why)?,
    }
    match params.range() {
        Ok(range) => {
            for time in [range.start, range.end].into_iter().flatten() {
                reread(time, &name)?;
            }
        }
        Err(why) => error(&why)?,
    }
    match params.get() {
        Ok(cut) => {
            reread(cut.start, &name)?;
            ensure(cut.filename.is_none_or(|f| !f.is_empty() && f.len() <= 3 * MAX_ECHO), "a filename past bounds")?;
        }
        Err(why) => error(&why)?,
    }
    Ok(())
}

fn ensure(holds: bool, what: &str) -> Result<(), String> {
    if holds { Ok(()) } else { Err(what.to_owned()) }
}

/// An error is bounded, and its body holds no byte JSON may not.
fn error(why: &str) -> Result<(), String> {
    ensure(!why.is_empty() && why.len() <= MAX_ERROR, "an error past bounds")?;
    let body = error_json(why);
    ensure(body.ends_with("\"}") && !body.chars().any(|c| u32::from(c) < 0x20), "a body that is not JSON")
}

/// A time taken is written and read back as the same instant, and listed.
fn reread(time: WallTime, name: &str) -> Result<(), String> {
    let written = time.to_string();
    // The first and last years can be written in a year next to them, which
    // four digits do not hold.
    let again = WallTime::parse(written.as_bytes());
    let edge = written.starts_with("-0") || written.starts_with("10000");
    if !edge {
        ensure(again == Ok(time), &format!("{written} read back as {again:?}"))?;
    }
    let body = list_json(&[Span { start: time, duration: Duration::from_secs(1) }], "http://h/get", name);
    ensure(body.starts_with("[{\"start\":\"") && body.ends_with("\"}]"), "a list that is not one")
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    /// Queries as clients write them, and as they get them wrong.
    fn query() -> impl Strategy<Value = String> {
        let key = prop_oneof![
            Just("path"),
            Just("src"),
            Just("start"),
            Just("end"),
            Just("duration"),
            Just("format"),
            Just("filename"),
            Just("limit"),
            Just("offset"),
            Just("x"),
        ];
        let value = prop_oneof![
            Just(String::new()),
            "(cam|\\.\\.|a/b|/a|CON|%2e%2e|%00|%ff)",
            "[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{1,2}:[0-9]{2}:[0-9]{2}([.,][0-9]{1,12})?(Z|%2B[0-9]{2}:[0-9]{2}|-[0-9]{2}:[0-9]{2})",
            "(0000|9999)-(01|12)-(01|31)T(00|23):00:00(Z|%2B24:00|-24:00)",
            "-?[0-9]{0,22}(\\.[0-9]{0,22})?(ns|us|ms|s|m|h|e[0-9]{1,3})?",
            "(fmp4|mp4|ts|nan|inf|0x1p4)",
            "[ -~%+;=]{0,40}",
        ];
        prop::collection::vec((key, value), 0..8)
            .prop_map(|pairs| pairs.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&"))
    }

    fn cases() -> u32 {
        std::env::var("PROPTEST_CASES").ok().and_then(|n| n.parse().ok()).unwrap_or(2048)
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(cases()))]

        #[test]
        fn playback_query_random_bytes(data in prop::collection::vec(any::<u8>(), 0..600)) {
            prop_assert_eq!(playback_query(&data), Ok(()));
        }

        #[test]
        fn playback_query_as_written(text in query()) {
            prop_assert_eq!(playback_query(text.as_bytes()), Ok(()));
        }
    }
}
