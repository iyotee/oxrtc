//! The own-depacketizer seam (F30 CDC2): dispatch, the cap, the loss and the ratchet.

use bytes::Bytes;

use super::own::{Built, Entry, FrameRtp, RtpIn};
use super::*;

/// A frame per marker packet: the payloads since the last marker, joined.
#[derive(Default)]
struct Joiner {
    held: Vec<u8>,
    losses: u32,
    resets: u32,
}

impl FrameRtp for Joiner {
    fn push(&mut self, packet: RtpIn<'_>, out: &mut Vec<Depacketized>) -> Result<(), String> {
        self.losses += u32::from(packet.loss);
        self.held.extend_from_slice(packet.payload);
        if packet.marker {
            out.push(Depacketized {
                pts: packet.elapsed,
                keyframe: true,
                data: Bytes::from(std::mem::take(&mut self.held)),
                new_parameters: false,
            });
        }
        Ok(())
    }

    fn params(&self) -> CodecParams {
        CodecParams::Aac { config: Bytes::from_static(&[1, 2]) }
    }

    fn pending(&self) -> usize {
        self.held.len()
    }

    fn reset(&mut self) {
        self.held.clear();
        self.resets += 1;
    }
}

fn build_joiner(spec: &DepacketizerSpec) -> Option<Built> {
    (spec.encoding == "x-joiner").then(|| Ok(Box::new(Joiner::default()) as Box<dyn FrameRtp>))
}

fn refusing(spec: &DepacketizerSpec) -> Option<Built> {
    (spec.encoding == "x-refused").then(|| Err("fmtp refused".to_owned()))
}

const TEST_REGISTRY: &[Entry] =
    &[Entry { codecs: &[Codec::Klv], build: refusing }, Entry { codecs: &[Codec::Klv], build: build_joiner }];

fn spec(encoding: &str) -> DepacketizerSpec {
    DepacketizerSpec {
        media: "audio".into(),
        encoding: encoding.into(),
        clock_rate: NonZeroU32::new(8000).unwrap(),
        channels: None,
        fmtp: None,
    }
}

fn rtp(seq: u16, ts: u32, marker: bool, payload: &[u8]) -> Vec<u8> {
    let mut p = vec![0x80, (u8::from(marker) << 7) | 96];
    p.extend_from_slice(&seq.to_be_bytes());
    p.extend_from_slice(&ts.to_be_bytes());
    p.extend_from_slice(&[1, 2, 3, 4]);
    p.extend_from_slice(payload);
    p
}

#[test]
fn the_registry_holds_the_web_and_mpeg_codecs_and_claims_nothing_else() {
    assert!(own::REGISTRY.iter().all(|entry| !entry.codecs.is_empty()));
    let held: Vec<Codec> = own::REGISTRY.iter().flat_map(|entry| entry.codecs.iter().copied()).collect();
    for codec in [
        Codec::Vp8,
        Codec::Vp9,
        Codec::Av1,
        Codec::Mpeg4Video,
        Codec::Mpeg12Video,
        Codec::MpegAudio,
        Codec::Ac3,
        Codec::Eac3,
        Codec::Aac,
    ] {
        assert!(held.contains(&codec), "{codec:?} is not in the registry");
    }
    assert!(own::for_spec(&spec("x-joiner")).is_none());
    assert!(TrackDepacketizer::new(spec("x-joiner"), Codec::Klv, 1000).is_err());
}

#[test]
fn an_encoding_retina_has_stays_retina_s() {
    let d = TrackDepacketizer::new_in(TEST_REGISTRY, spec("pcma"), Codec::Pcma, 1000).unwrap();
    assert!(matches!(d.engine, Engine::Retina { .. }));
}

#[test]
fn an_own_depacketizer_gets_the_extended_timestamp_the_marker_and_the_loss() {
    let mut d = TrackDepacketizer::new_in(TEST_REGISTRY, spec("x-joiner"), Codec::Klv, 1000).unwrap();
    let mut out = Vec::new();
    d.push(&rtp(10, 5000, false, b"ab"), &mut out).unwrap();
    d.push(&rtp(13, 5000, true, b"cd"), &mut out).unwrap();
    d.push(&rtp(14, 5400, true, b"e"), &mut out).unwrap();
    assert_eq!(out.len(), 2);
    assert_eq!((out[0].pts, &out[0].data[..]), (0, &b"abcd"[..]));
    assert_eq!((out[1].pts, &out[1].data[..]), (400, &b"e"[..]));
    assert_eq!(d.params(), CodecParams::Aac { config: Bytes::from_static(&[1, 2]) });
}

#[test]
fn a_builder_s_refusal_is_the_error_and_a_foreign_spec_keeps_retina_s() {
    let refused = TrackDepacketizer::new_in(TEST_REGISTRY, spec("x-refused"), Codec::Klv, 1000).unwrap_err();
    assert_eq!(refused, "fmtp refused");
    let unknown = TrackDepacketizer::new_in(TEST_REGISTRY, spec("x-unknown"), Codec::Klv, 1000).unwrap_err();
    assert_ne!(unknown, "fmtp refused");
}

#[test]
fn the_cap_holds_for_the_frame_in_progress_and_for_the_frames_out() {
    let mut d = TrackDepacketizer::new_in(TEST_REGISTRY, spec("x-joiner"), Codec::Klv, 100).unwrap();
    let mut out = Vec::new();
    d.push(&rtp(1, 0, false, &[7; 60]), &mut out).unwrap();
    // 120 bytes held: over the cap, refused, and the depacketizer starts over.
    assert!(d.push(&rtp(2, 0, false, &[7; 60]), &mut out).is_err());
    assert!(out.is_empty());
    d.push(&rtp(3, 90, true, &[8; 10]), &mut out).unwrap();
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].data.len(), 10);
    // One packet that closes a frame over the cap: the frame is not given out.
    assert!(d.push(&rtp(4, 180, true, &[9; 101]), &mut out).is_err());
    assert_eq!(out.len(), 1);
}

#[test]
fn a_run_of_losses_too_long_to_account_for_resets_an_own_depacketizer_too() {
    let mut d = TrackDepacketizer::new_in(TEST_REGISTRY, spec("x-joiner"), Codec::Klv, 1 << 20).unwrap();
    let mut out = Vec::new();
    d.push(&rtp(0, 0, false, b"a"), &mut out).unwrap();
    // Gaps of 0x7000 sequence numbers twice, no frame between: the second run
    // would overflow retina's counter, so the front starts over.
    d.push(&rtp(0x7001, 1, false, b"b"), &mut out).unwrap();
    d.push(&rtp(0xe002, 2, false, b"c"), &mut out).unwrap();
    d.push(&rtp(0xe003, 3, true, b"d"), &mut out).unwrap();
    assert_eq!(out.len(), 1);
    assert_eq!(&out[0].data[..], b"cd", "what was held before the reset is gone");
}

#[test]
fn every_codec_is_carried_or_listed_with_a_reason() {
    oxrtc_core::carry::assert_every_codec_listed("oxrtc-depacketize", carries);
    for (codec, _) in UNSUPPORTED {
        assert!(!RETINA_CODECS.contains(codec), "{codec:?} is in both tables");
    }
}
