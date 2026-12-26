//! The microphone's codec choice and its states.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use oxrtc_core::{Codec, TalkFormat};

use super::*;
use crate::mic_offer::MicCodec;

fn opus() -> MicCodec {
    MicCodec { codec: Codec::Opus, pt: 111, clock_rate: 48000, channels: 2 }
}
fn pcmu() -> MicCodec {
    MicCodec { codec: Codec::Pcmu, pt: 0, clock_rate: 8000, channels: 1 }
}
fn pcma() -> MicCodec {
    MicCodec { codec: Codec::Pcma, pt: 8, clock_rate: 8000, channels: 1 }
}
fn fmt(codec: Codec, rate: u32, channels: u16) -> TalkFormat {
    TalkFormat::new(codec, rate, channels)
}
fn never(_: &TalkFormat, _: &TalkFormat) -> bool {
    false
}
fn any_into_g711(_: &TalkFormat, speaker: &TalkFormat) -> bool {
    matches!(speaker.codec, Codec::Pcma | Codec::Pcmu)
}
fn names(c: &MicCodec) -> String {
    format!("{:?}", c.codec)
}

/// Where the choice is the same as go2rtc's, the answer is the same: the
/// speaker's own G.711, passed through, whatever the page prefers.
#[test]
fn a_speaker_that_takes_g711_gets_the_pages_g711_untouched() {
    let page = [opus(), pcmu(), pcma()];
    let (codec, speaker, converted) = choose(&page, &[fmt(Codec::Pcma, 8000, 1)], &never).unwrap();
    assert_eq!((names(&codec), speaker.name(), converted), ("Pcma".to_owned(), "pcma/8000".to_owned(), false));
    let (codec, _, converted) = choose(&page, &[fmt(Codec::Pcmu, 8000, 1)], &any_into_g711).unwrap();
    assert_eq!((names(&codec), converted), ("Pcmu".to_owned(), false), "a pass-through is preferred to a conversion");
}

#[test]
fn the_speakers_order_decides_among_what_passes_through() {
    let page = [opus(), pcma(), pcmu()];
    let speaker = [fmt(Codec::Pcmu, 8000, 1), fmt(Codec::Pcma, 8000, 1)];
    let (codec, ..) = choose(&page, &speaker, &never).unwrap();
    assert_eq!(codec.codec, Codec::Pcmu);
}

#[test]
fn opus_goes_through_the_adapter_to_what_the_speaker_takes() {
    let page = [pcmu(), opus()];
    let speaker = [fmt(Codec::Aac, 16000, 1)];
    // Anything into AAC, as the adapter would say with an encoder for it.
    let to_aac = |_: &TalkFormat, s: &TalkFormat| s.codec == Codec::Aac;
    let (codec, to, converted) = choose(&page, &speaker, &to_aac).unwrap();
    assert_eq!(
        (codec.codec, to.name(), converted),
        (Codec::Opus, "aac/16000".to_owned(), true),
        "Opus is the page's best sound"
    );
    // An adapter that only takes G.711 in leaves Opus out.
    let g711_only = |i: &TalkFormat, s: &TalkFormat| s.codec == Codec::Aac && i.codec == Codec::Pcmu;
    assert_eq!(choose(&page, &speaker, &g711_only).unwrap().0.codec, Codec::Pcmu);
}

#[test]
fn with_no_adapter_only_the_speakers_own_sound_is_taken() {
    let reason = choose(&[opus()], &[fmt(Codec::Pcma, 8000, 1)], &never).unwrap_err();
    assert_eq!(reason, "no codec in common: the page sends opus/48000/2, the speaker takes pcma/8000");
    let reason = choose(&[], &[fmt(Codec::Pcma, 8000, 1)], &never).unwrap_err();
    assert!(reason.contains("none this server receives"), "{reason}");
}

#[test]
fn opus_to_an_opus_speaker_is_a_pass_through_when_the_channels_agree() {
    let (codec, _, converted) = choose(&[opus()], &[fmt(Codec::Opus, 48000, 2)], &never).unwrap();
    assert_eq!((codec.codec, converted), (Codec::Opus, false));
    assert!(choose(&[opus()], &[fmt(Codec::Opus, 48000, 1)], &never).is_err(), "mono is another sound");
}

#[test]
fn a_state_reads_as_one_line() {
    assert_eq!(MicState::Waiting.text(), "idle");
    assert_eq!(MicState::Active { speaker: "pcma/8000".into() }.text(), "active");
    assert_eq!(MicState::Unavailable { reason: "no speaker: x".into() }.text(), "unavailable: no speaker: x");
    assert_eq!(
        MicState::Ended { reason: "taken over by a newer line".into() }.text(),
        "ended: taken over by a newer line"
    );
}
