//! Which RTP encodings a listening source maps to a core codec: one row each,
//! as in the RTSP client's table (F30 CDC2) and for the same reason: a lane that
//! carries a new codec adds a row here and nothing else.
//!
//! The rows are the encodings `oxrtc-depacketize` has a depacketizer for.
//! [`carries`] is this crate's half of the ratchet of `oxrtc_core::carry`.

use oxrtc_core::{Carry, Codec};

/// One RTP encoding the source carries.
struct Row {
    /// SDP media types the encoding is accepted in.
    media: &'static [&'static str],
    /// The rtpmap encoding name, lower case.
    encoding: &'static str,
    codec: Codec,
}

/// Every encoding mapped, by (media, name).
const ENCODINGS: &[Row] = &[
    Row { media: &["video"], encoding: "h264", codec: Codec::H264 },
    Row { media: &["video"], encoding: "h265", codec: Codec::H265 },
    Row { media: &["video", "image"], encoding: "jpeg", codec: Codec::Jpeg },
    Row { media: &["audio"], encoding: "pcma", codec: Codec::Pcma },
    Row { media: &["audio"], encoding: "pcmu", codec: Codec::Pcmu },
    Row { media: &["audio"], encoding: "mpeg4-generic", codec: Codec::Aac },
    Row { media: &["audio"], encoding: "opus", codec: Codec::Opus },
    Row { media: &["audio"], encoding: "l16", codec: Codec::L16 },
];

/// Why every other codec is not carried here.
const NOT_YET: &str = "no RTP depacketizer is wired to a listening source for it yet (its own lane adds the row)";

/// The core codec for an SDP media type and an encoding name, or `None`.
pub(crate) fn by_encoding(media: &str, encoding_name: &str) -> Option<Codec> {
    let name = encoding_name.to_ascii_lowercase();
    ENCODINGS.iter().find(|row| row.encoding == name && row.media.contains(&media)).map(|row| row.codec)
}

/// Whether a listening source carries `codec`, or why not.
pub fn carries(codec: Codec) -> Carry {
    if ENCODINGS.iter().any(|row| row.codec == codec) { Carry::Yes } else { Carry::No(NOT_YET) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_codec_is_carried_or_listed_with_a_reason() {
        oxrtc_core::carry::assert_every_codec_listed("oxrtc-rawnet", carries);
    }

    #[test]
    fn what_the_depacketizer_lacks_is_not_carried_here() {
        for row in ENCODINGS {
            assert!(oxrtc_depacketize::carries(row.codec).is_yes(), "{:?}", row.codec);
        }
    }

    #[test]
    fn the_encoding_names_are_read_in_any_case() {
        assert_eq!(by_encoding("video", "H264"), Some(Codec::H264));
        assert_eq!(by_encoding("audio", "MPEG4-GENERIC"), Some(Codec::Aac));
        assert_eq!(by_encoding("audio", "h264"), None);
    }
}
