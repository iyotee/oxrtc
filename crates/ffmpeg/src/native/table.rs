//! The native sound transcode's codecs, in one table (F30 CDC2): the core
//! codec each of the audio crate's input codings reads, and the core codec
//! each of its output codings is published as. `stream.rs` and `publish.rs`
//! each had a match of their own; a lane that teaches the audio crate a coding
//! (G.722, G.726, 8 and 24-bit PCM: AUD2 to AUD4) adds its row here.

use oxrtc_audio::transcode::{InputCodec, OutputCodec};
use oxrtc_core::{Carry, Codec};

/// One codec of the native transcode.
struct Row {
    codec: Codec,
    /// What the transcode reads it with, if it reads it.
    input: Option<InputCodec>,
    /// The output codings published as this codec.
    outputs: &'static [OutputCodec],
}

const ROWS: &[Row] = &[
    Row { codec: Codec::Opus, input: None, outputs: &[OutputCodec::Opus] },
    Row { codec: Codec::Pcma, input: Some(InputCodec::Alaw), outputs: &[OutputCodec::Alaw] },
    Row { codec: Codec::Pcmu, input: Some(InputCodec::Ulaw), outputs: &[OutputCodec::Ulaw] },
    // A G.722 output is delivered as the 16 kHz samples it decodes to.
    Row { codec: Codec::L16, input: Some(InputCodec::L16), outputs: &[OutputCodec::L16, OutputCodec::G722] },
];

/// Codecs the native transcode neither reads nor writes yet, each with the reason.
const UNSUPPORTED: &[(Codec, &str)] = &[
    (Codec::H264, "a picture codec: the native transcode is sound only"),
    (Codec::H265, "a picture codec: the native transcode is sound only"),
    (Codec::Jpeg, "a picture codec: the native transcode is sound only"),
    (Codec::Vp8, "a picture codec: the native transcode is sound only"),
    (Codec::Vp9, "a picture codec: the native transcode is sound only"),
    (Codec::Av1, "a picture codec: the native transcode is sound only"),
    (Codec::Mpeg4Video, "a picture codec: the native transcode is sound only"),
    (Codec::Mpeg12Video, "a picture codec: the native transcode is sound only"),
    (Codec::Aac, "no native AAC decoder: FFmpeg reads it"),
    (Codec::G722, "no native G.722 decoder yet (F30 AUD2)"),
    (Codec::G726, "no native G.726 decoder yet (F30 AUD3)"),
    (Codec::MpegAudio, "no native MPEG audio decoder: FFmpeg reads it"),
    (Codec::Ac3, "no native AC-3 decoder: FFmpeg reads it"),
    (Codec::Eac3, "no native E-AC-3 decoder: FFmpeg reads it"),
    (Codec::Flac, "no native FLAC decoder: FFmpeg reads it"),
    (Codec::L8, "no native 8-bit PCM decoder yet (F30 AUD4)"),
    (Codec::L24, "no native 24-bit PCM decoder yet (F30 AUD4)"),
    (Codec::Klv, "metadata, not sound"),
    (Codec::PassVideo, "pass-through media is relayed, never transcoded"),
    (Codec::PassAudio, "pass-through media is relayed, never transcoded"),
    (Codec::PassData, "pass-through media is relayed, never transcoded"),
];

/// What the transcode reads `codec` with.
pub(crate) fn input_codec(codec: Codec) -> Option<InputCodec> {
    ROWS.iter().find(|row| row.codec == codec).and_then(|row| row.input)
}

/// The core codec a transcode output is published as.
pub(crate) fn codec_of_output(output: OutputCodec) -> Codec {
    ROWS.iter().find(|row| row.outputs.contains(&output)).map_or(Codec::L16, |row| row.codec)
}

/// Whether the native transcode reads `codec`, or why not.
pub fn carries(codec: Codec) -> Carry {
    let carried: Vec<Codec> = ROWS.iter().filter(|row| row.input.is_some()).map(|row| row.codec).collect();
    if codec == Codec::Opus {
        return Carry::No("Opus is an output of the native transcode only: nothing here decodes it");
    }
    Carry::from_tables(codec, &carried, UNSUPPORTED)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_codec_is_carried_or_listed_with_a_reason() {
        oxrtc_core::carry::assert_every_codec_listed("oxrtc-ffmpeg (native audio)", carries);
        for (codec, _) in UNSUPPORTED {
            assert!(ROWS.iter().all(|row| row.codec != *codec), "{codec:?} is a row and unsupported");
        }
    }

    #[test]
    fn the_mappings_are_the_ones_the_matches_had() {
        assert_eq!(input_codec(Codec::Pcma), Some(InputCodec::Alaw));
        assert_eq!(input_codec(Codec::Pcmu), Some(InputCodec::Ulaw));
        assert_eq!(input_codec(Codec::L16), Some(InputCodec::L16));
        assert_eq!(input_codec(Codec::Opus), None);
        assert_eq!(input_codec(Codec::Aac), None);
        for (output, codec) in [
            (OutputCodec::Opus, Codec::Opus),
            (OutputCodec::Alaw, Codec::Pcma),
            (OutputCodec::Ulaw, Codec::Pcmu),
            (OutputCodec::L16, Codec::L16),
            (OutputCodec::G722, Codec::L16),
        ] {
            assert_eq!(codec_of_output(output), codec, "{output:?}");
        }
    }
}
