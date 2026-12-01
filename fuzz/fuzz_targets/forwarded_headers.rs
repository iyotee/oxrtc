//! The headers a trusted proxy sets about the client (D62): a peer that is not
//! listed is never believed, the first hop from the right that is not listed
//! is the client, what a forger writes to its left changes nothing.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_net::fuzzing::forwarded_headers(data) {
        panic!("{broken}");
    }
});
