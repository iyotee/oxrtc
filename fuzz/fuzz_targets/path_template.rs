//! A template with `$G<n>`, `$MTX_PATH` and `$MTX_QUERY`, a query, a name and
//! the groups a pattern captured: `template NUL query NUL name NUL group NUL
//! group ...`. The output is at most 4096 bytes; a query, a name or a group
//! adds no `#`, control byte, space, backslash or non-ASCII character to it
//! (an `#` of a query is `%23`); `$MTX_QUERY` before any `?` is refused when
//! the template is read; the same output comes twice; and, when no value
//! needs encoding, it is MediaMTX's replacement from the highest group down.
//! Its proptest twins are `oxrtc-core`'s `any_bytes_keep_the_template_bounds`
//! and `a_template_of_placeholders_follows_the_highest_group_first_rule`.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_core::paths::fuzzing::template_bytes(data) {
        panic!("{broken}");
    }
});
