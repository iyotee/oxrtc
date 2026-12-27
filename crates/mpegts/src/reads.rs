//! What [`crate::TsSource`] reads, per core codec (F30 CDC3): the other half of
//! [`crate::carries`], which answers for the writer. `docs/CODECS.md` holds its
//! "MPEG-TS in" column to this answer; a lane that teaches the reader a stream
//! type moves the codec from the second table to the first in the same commit.

use oxrtc_core::{Carry, Codec};

/// The codecs `TsSource` turns into tracks and frames.
const READ: &[Codec] = &[Codec::H264, Codec::H265, Codec::Aac, Codec::Opus, Codec::Pcma, Codec::Pcmu];

/// The codecs it does not read, each with the reason.
const UNREAD: &[(Codec, &str)] = &[
    (Codec::Jpeg, "Motion JPEG in MPEG-TS: no stream type"),
    (Codec::L16, "16-bit PCM in MPEG-TS: no stream type"),
    (Codec::Vp8, "VP8 in MPEG-TS: no registered stream type"),
    (Codec::Vp9, "VP9 in MPEG-TS: no registered stream type"),
    (Codec::Av1, "AV1 in MPEG-TS: not read yet (F30 WEB6)"),
    (Codec::Mpeg4Video, "MPEG-4 Part 2 in MPEG-TS: not read yet (F30 MPG6)"),
    (Codec::Mpeg12Video, "MPEG-1 and MPEG-2 video in MPEG-TS: not read yet (F30 MPG6)"),
    (Codec::G722, "G.722 in MPEG-TS: no stream type"),
    (Codec::G726, "G.726 in MPEG-TS: no stream type"),
    (Codec::MpegAudio, "MPEG audio in MPEG-TS: not read yet (F30 MPG6)"),
    (Codec::Ac3, "AC-3 in MPEG-TS: not read yet (F30 MPG6)"),
    (Codec::Eac3, "E-AC-3 in MPEG-TS: not read yet (F30 MPG6)"),
    (Codec::Flac, "FLAC in MPEG-TS: no stream type"),
    (Codec::L8, "8-bit PCM in MPEG-TS: no stream type"),
    (Codec::L24, "24-bit PCM in MPEG-TS: no stream type"),
    (Codec::Klv, "KLV in MPEG-TS: not read yet (F30 MPG7)"),
    (Codec::PassVideo, "pass-through media is relayed over RTSP only"),
    (Codec::PassAudio, "pass-through media is relayed over RTSP only"),
    (Codec::PassData, "pass-through media is relayed over RTSP only"),
];

/// Whether the TS reader turns `codec` into a track, or why not.
pub fn reads(codec: Codec) -> Carry {
    Carry::from_tables(codec, READ, UNREAD)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_codec_is_read_or_listed_with_a_reason() {
        oxrtc_core::carry::assert_every_codec_listed("oxrtc-mpegts (reader)", reads);
        for (codec, _) in UNREAD {
            assert!(!READ.contains(codec), "{codec:?} is read and listed unread");
        }
    }
}
