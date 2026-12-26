//! Which RTP encodings the RTSP client maps to a core codec: one row each, so a
//! lane that carries a new codec adds a row here and nothing else in
//! `codec.rs` (F30 CDC2).
//!
//! Two tables. [`ENCODINGS`] maps an SDP media type and an `a=rtpmap` encoding
//! name; [`STATIC_TYPES`] maps a static payload type (RFC 3551) for a media
//! section that has no rtpmap line at all, as go2rtc's `UnmarshalCodec` does.
//! [`carries`] is the crate's half of the ratchet of `oxrtc_core::carry`.

use oxrtc_core::{Carry, Codec};

/// One RTP encoding the client carries.
struct Row {
    /// SDP media types the encoding is accepted in.
    media: &'static [&'static str],
    /// The rtpmap encoding name, lower case.
    encoding: &'static str,
    codec: Codec,
}

/// Every encoding the client maps, by (media, name).
const ENCODINGS: &[Row] = &[
    Row { media: &["video"], encoding: "h264", codec: Codec::H264 },
    Row { media: &["video"], encoding: "h265", codec: Codec::H265 },
    Row { media: &["video", "image"], encoding: "jpeg", codec: Codec::Jpeg },
    Row { media: &["audio"], encoding: "pcma", codec: Codec::Pcma },
    Row { media: &["audio"], encoding: "pcmu", codec: Codec::Pcmu },
    Row { media: &["audio"], encoding: "mpeg4-generic", codec: Codec::Aac },
    Row { media: &["audio"], encoding: "opus", codec: Codec::Opus },
    Row { media: &["audio"], encoding: "l16", codec: Codec::L16 },
    // F30 MPG3. go2rtc 1.9.15 writes an empty media type for what it does not know
    // (`m= 0 RTP/AVP 96`): the encoding name alone says what these are.
    Row { media: &["video", ""], encoding: "mp4v-es", codec: Codec::Mpeg4Video },
    Row { media: &["video", ""], encoding: "mpv", codec: Codec::Mpeg12Video },
    Row { media: &["audio", ""], encoding: "mpa", codec: Codec::MpegAudio },
    Row { media: &["audio", ""], encoding: "ac3", codec: Codec::Ac3 },
    Row { media: &["audio", ""], encoding: "eac3", codec: Codec::Eac3 },
    // RFC 3016 section 6: converted to raw AAC access units, carried as AAC.
    Row { media: &["audio", ""], encoding: "mp4a-latm", codec: Codec::Aac },
    Row { media: &["video"], encoding: "vp8", codec: Codec::Vp8 },
    Row { media: &["video"], encoding: "vp9", codec: Codec::Vp9 },
    Row { media: &["video"], encoding: "av1", codec: Codec::Av1 },
];

/// Static payload types (RFC 3551 tables 4 and 5) of a codec carried today,
/// for a media section with no rtpmap: (payload type, media, codec).
const STATIC_TYPES: &[(u8, &str, Codec)] = &[
    (0, "audio", Codec::Pcmu),
    (8, "audio", Codec::Pcma),
    (10, "audio", Codec::L16),
    (14, "audio", Codec::MpegAudio),
    (11, "audio", Codec::L16),
    (26, "video", Codec::Jpeg),
    (32, "video", Codec::Mpeg12Video),
];

/// Codecs the client does not carry yet, each with the reason (and the lane).
const UNSUPPORTED: &[(Codec, &str)] = &[
    (Codec::G722, "G.722 is not mapped yet (F30 AUD2)"),
    (Codec::G726, "G.726 is not mapped yet (F30 AUD3)"),
    (Codec::Flac, "FLAC has no RTP payload format; it arrives from files and containers"),
    (Codec::L8, "L8 is not mapped yet (F30 AUD4)"),
    (Codec::L24, "L24 is not mapped yet (F30 AUD4)"),
    (Codec::Klv, "no KLV depacketizer yet (F30 MPG7)"),
    (Codec::PassVideo, "pass-through of unknown video is F30 CDC7"),
    (Codec::PassAudio, "pass-through of unknown sound is F30 CDC7"),
    (Codec::PassData, "pass-through of unknown metadata is F30 CDC7"),
];

/// The core codec for an SDP media type and an encoding name, or `None`.
pub(crate) fn by_encoding(media: &str, encoding_name: &str) -> Option<Codec> {
    let name = encoding_name.to_ascii_lowercase();
    ENCODINGS.iter().find(|row| row.encoding == name && row.media.contains(&media)).map(|row| row.codec)
}

/// The core codec for a static payload type of a media section without rtpmap.
pub(crate) fn by_static_type(payload_type: u8, media: &str) -> Option<Codec> {
    STATIC_TYPES.iter().find(|(pt, m, _)| *pt == payload_type && *m == media).map(|(_, _, codec)| *codec)
}

/// Whether the client carries `codec`, or why not.
pub fn carries(codec: Codec) -> Carry {
    let carried: Vec<Codec> = ENCODINGS.iter().map(|row| row.codec).collect();
    Carry::from_tables(codec, &carried, UNSUPPORTED)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_codec_is_carried_or_listed_with_a_reason() {
        oxrtc_core::carry::assert_every_codec_listed("oxrtc-rtsp-client", carries);
    }

    #[test]
    fn no_codec_is_both_carried_and_unsupported() {
        for (codec, _) in UNSUPPORTED {
            assert!(ENCODINGS.iter().all(|row| row.codec != *codec), "{codec:?} is in both tables");
        }
    }

    #[test]
    fn a_static_type_names_a_carried_codec_of_its_media() {
        for (pt, media, codec) in STATIC_TYPES {
            assert!(carries(*codec).is_yes(), "static type {pt}: {codec:?} is not carried");
            assert_eq!(codec.kind().as_str(), *media, "static type {pt}");
            assert_eq!(by_static_type(*pt, media), Some(*codec));
        }
        assert_eq!(by_static_type(0, "video"), None);
        assert_eq!(by_static_type(96, "audio"), None);
    }
}
