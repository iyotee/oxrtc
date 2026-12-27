//! A path pattern and a name: `pattern NUL name`. The pattern is compiled
//! within its bounds (1024 bytes, 32 groups, 1 MiB compiled, Go's repetition
//! rules), matched against the name in time linear in the name whatever the
//! pattern, its captures are pieces of the name and as many as its groups, and
//! a pattern of the safe subset (letters, `.`, `^`, `$`, starred items) gives
//! the answer of a naive matcher; the name is read as a stream name and as a
//! client's path (the second implies the first). Its proptest twins are
//! `oxrtc-core`'s `any_bytes_keep_the_pattern_bounds`,
//! `a_simple_pattern_agrees_with_a_naive_matcher` and
//! `any_bytes_keep_the_name_rules`.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_core::paths::fuzzing::pattern_bytes(data) {
        panic!("{broken}");
    }
    let name = data.split(|b| *b == 0).nth(1).unwrap_or_default();
    if let Err(broken) = oxrtc_core::paths::fuzzing::name_bytes(name) {
        panic!("{broken}");
    }
});
