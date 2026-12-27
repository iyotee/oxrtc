//! A source spec (the configuration and `PUT /api/streams` carry them), the
//! options of a camera source read from it (`#transport`, `#media`,
//! `#backchannel`, `rtspx://`), a consumer query (`?video=h264&audio`, from
//! `DESCRIBE` URLs and the API), and the name a client chooses to publish under
//! (D80), and the options of a pulled WebRTC source (`webrtc:`, `whep://`,
//! `wheps://`, F29 WH1).
#![no_main]

use libfuzzer_sys::fuzz_target;
use oxrtc_core::{PublishPolicy, RESERVED_PREFIX, SourceSpec, Want, validate_publish_name};

fuzz_target!(|data: &[u8]| {
    if let Err(broken) = oxrtc_rtsp_client::fuzzing::camera_source(data) {
        panic!("{broken}");
    }
    if let Err(broken) = oxrtc_webrtc::fuzzing::pull_source(data) {
        panic!("{broken}");
    }
    let Ok(text) = std::str::from_utf8(data) else { return };
    if let Ok(spec) = SourceSpec::parse(text) {
        let _ = (spec.scheme(), spec.base(), spec.fragments().count(), spec.redacted());
    }
    let _ = Want::from_query(text);
    let _ = text.parse::<PublishPolicy>();
    // A name that passes can never leave its place: no separator, no dot at
    // its start, nothing of the reserved namespace.
    if validate_publish_name(text).is_ok() {
        assert!(!text.is_empty() && text.len() <= 128);
        assert!(!text.contains(['/', '\\', '\0', ' ', '?', '#', '%', ':']));
        assert!(!text.starts_with('.') && !text.starts_with(RESERVED_PREFIX));
    }
});
