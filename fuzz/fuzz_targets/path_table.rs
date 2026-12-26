//! A table of path entries drawn from a grammar (the bytes are the choices of
//! a generator: how many entries, which key, which source, which names): an
//! error never holds the credential every generated source carries; `find`
//! gives the entry of the linear reading of MediaMTX's rule (exact name, then
//! the patterns in the byte order of their text, then the alias; only a name a
//! client could choose reaches a pattern), is deterministic, and returns the
//! pattern's own captures; a table against itself changes nothing, against
//! nothing removes every entry. Its proptest twin is `oxrtc-core`'s
//! `any_bytes_build_a_table_that_answers_as_the_linear_reading_does`.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_core::paths::fuzzing::table_bytes(data) {
        panic!("{broken}");
    }
});
