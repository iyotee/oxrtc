//! The fuzz targets' harnesses on stable, under proptest, and the committed seeds.

use std::path::Path;

use proptest::prelude::*;

use super::fuzzing::{base64_body, frames, head};

/// Cases per property: 1000 in `cargo test`, more with
/// `OXRTC_PROPTEST_CASES=200000` (see `fuzz/README.md`).
fn cases() -> u32 {
    std::env::var("OXRTC_PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
}

/// Frame headers close to valid: every opcode, both mask bits, each length form.
fn frame_like() -> impl Strategy<Value = Vec<u8>> {
    let one = (any::<u8>(), any::<bool>(), 0usize..300, any::<u8>()).prop_map(|(first, masked, len, fill)| {
        // Mostly a final, unreserved data or control frame.
        let first = if first % 4 == 0 { first } else { 0x80 | [0, 1, 2, 8, 9, 10][usize::from(first) % 6] };
        let mut out = vec![first];
        let bit = u8::from(masked) << 7;
        if len < 126 {
            out.push(bit | len as u8);
        } else {
            out.push(bit | 126);
            out.extend((len as u16).to_be_bytes());
        }
        if masked {
            out.extend([fill; 4]);
        }
        out.extend(vec![fill; len]);
        out
    });
    prop::collection::vec(one, 0..6).prop_map(|f| f.concat())
}

/// Heads close to what a tunnel opens with.
fn head_like() -> impl Strategy<Value = Vec<u8>> {
    let line = prop::sample::select(vec![
        "Host: a",
        "Upgrade: websocket",
        "Connection: Upgrade",
        "Sec-WebSocket-Version: 13",
        "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==",
        "Sec-WebSocket-Protocol: binary",
        "Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=",
        "x-sessioncookie: 0123456789abcdef",
        "Origin: http://x",
        "A:",
        " folded",
        "no colon",
    ]);
    let start = prop::sample::select(vec![
        "GET /cam HTTP/1.1",
        "POST /cam HTTP/1.0",
        "HTTP/1.1 200 OK",
        "HTTP/1.1 101 Switching Protocols",
        "OPTIONS * RTSP/1.0",
    ]);
    (start, prop::collection::vec(line, 0..40), any::<bool>(), "[ -~]{0,40}").prop_map(|(start, lines, bare, rest)| {
        let end = if bare { "\n" } else { "\r\n" };
        let mut out = format!("{start}{end}");
        for line in lines {
            out.push_str(line);
            out.push_str(end);
        }
        out.push_str(end);
        out.push_str(&rest);
        out.into_bytes()
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    #[test]
    fn frames_of_any_bytes(input in prop::collection::vec(any::<u8>(), 0..600)) {
        prop_assert_eq!(frames(&input), Ok(()));
    }

    #[test]
    fn frames_of_frames(input in frame_like()) {
        prop_assert_eq!(frames(&input), Ok(()));
    }

    #[test]
    fn heads_of_any_bytes(input in prop::collection::vec(any::<u8>(), 0..600)) {
        prop_assert_eq!(head(&input), Ok(()));
    }

    #[test]
    fn heads_of_heads(input in head_like()) {
        prop_assert_eq!(head(&input), Ok(()));
    }

    #[test]
    fn base64_of_any_bytes(input in prop::collection::vec(any::<u8>(), 0..600)) {
        prop_assert_eq!(base64_body(&input), Ok(()));
    }

    #[test]
    fn base64_of_base64(input in "([A-Za-z0-9+/]{4}|[A-Za-z0-9+/]{2}==|\r\n| |=){0,60}") {
        prop_assert_eq!(base64_body(input.as_bytes()), Ok(()));
    }
}

type Harness = fn(&[u8]) -> Result<(), String>;

#[test]
fn the_committed_seeds_pass() {
    let seeds = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds");
    for (target, harness) in
        [("ws_frames", frames as Harness), ("http_tunnel_head", head), ("base64_stream", base64_body)]
    {
        let mut ran = 0;
        for entry in std::fs::read_dir(seeds.join(target)).unwrap() {
            let path = entry.unwrap().path();
            assert_eq!(harness(&std::fs::read(&path).unwrap()), Ok(()), "{}", path.display());
            ran += 1;
        }
        assert!(ran >= 2, "{target} has {ran} seeds");
    }
}
