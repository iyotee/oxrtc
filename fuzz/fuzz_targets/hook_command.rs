//! A MediaMTX `runOn*` command line, translated into a web hook or refused
//! (F23 HKB3).
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_hooks::fuzzing::hook_command(data) {
        panic!("{broken}");
    }
});
