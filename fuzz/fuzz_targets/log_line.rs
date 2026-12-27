//! One log event (F22LG2) from the input: a level, a module, a message and up
//! to 20 fields of hostile text (line breaks, quotes, escape sequences,
//! credentials in URLs, names of the line's own keys, 4 KiB values), written
//! in `text`, `color`, `json` and `jsonl` at every `log.time` and at any
//! instant and offset: each line is one line without a raw control
//! character, within a bound, free of the secret the scrubber knows, and in
//! the JSON layouts read back by an independent reader with the declared
//! keys and no key twice.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_logsink::fuzzing::log_line(data) {
        panic!("{broken}");
    }
});
