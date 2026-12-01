//! The PROXY protocol header a trusted proxy writes first on a connection
//! (D62): read within its bound, every proper prefix asks for more, the client
//! it names is read back from what is written.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_net::fuzzing::proxy_header(data) {
        panic!("{broken}");
    }
});
