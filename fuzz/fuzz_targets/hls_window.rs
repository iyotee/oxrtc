//! A sequence of reloads of an HLS live playlist (HSPL3): the input's pieces
//! read as playlists, then as the moves of an origin (advances, jumps,
//! restarts, delta updates, parts, ends), fed to a window: no segment or part
//! twice, a refused reload changes nothing, the window stays the playlist it
//! merged and within its bound.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_hls_playlist::fuzzing_window::window_bytes(data) {
        panic!("{broken}");
    }
});
