//! A Home Assistant configuration directory in one input (`configuration.yaml`,
//! `secrets.yaml`, `cameras.yaml` and three files of `cams/`, cut at 0x1E),
//! read for its `camera:` platforms: read or refused within the bounds (4 MiB a
//! file, 64 files, include depth 4, 4096 cameras, the node and text budget), no
//! file outside the set asked for, no panic, no secret in a `Debug`.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_hass::fuzzing::yaml_bytes(data) {
        panic!("{broken}");
    }
});
