//! The names the API gives each codec, in one table (F30 CDC2): go2rtc's SDP
//! name (the `producers` of `/api/streams`), MediaMTX's label (`/v3/paths`),
//! and the `codecs=` tokens of a Media Source Extensions string that ask for it
//! (`ws/mse.rs`). Each used to be a match of its own in `info.rs`,
//! `paths_tracks.rs` and `ws/mse.rs`; a lane that names a new codec sets its
//! row's fields and edits nothing else.
//!
//! One row per codec of [`Codec::ALL`], in its order; [`carries`] is the
//! ratchet of `oxrtc_core::carry` (a codec with no row is refused by name).

use oxrtc_core::{Carry, Codec};

/// What the API calls one codec.
pub(crate) struct Row {
    pub(crate) codec: Codec,
    /// go2rtc's (SDP's) upper-case codec name.
    pub(crate) sdp: &'static str,
    /// MediaMTX's label (`formatlabel.FormatToLabel`).
    pub(crate) label: &'static str,
    /// The RFC 6381 families an MSE `codecs=` entry asks this codec with.
    pub(crate) mse: &'static [&'static str],
    /// Whether the part of an entry after its family (`40.2` of `mp4a.40.2`)
    /// names this codec.
    pub(crate) mse_rest: fn(&str) -> bool,
}

fn any(_: &str) -> bool {
    true
}

/// `mp4a.40.x` is AAC; other object type indications (`mp4a.69`: MP3) are not.
fn aac_object(rest: &str) -> bool {
    rest == "40" || rest.starts_with("40.")
}

const fn row(codec: Codec, sdp: &'static str, label: &'static str) -> Row {
    Row { codec, sdp, label, mse: &[], mse_rest: any }
}

/// Every codec, in the order of [`Codec::ALL`].
const ROWS: &[Row] = &[
    Row { mse: &["avc1", "avc3"], ..row(Codec::H264, "H264", "H264") },
    Row { mse: &["hvc1", "hev1"], ..row(Codec::H265, "H265", "H265") },
    row(Codec::Jpeg, "JPEG", "M-JPEG"),
    Row { mse: &["opus"], ..row(Codec::Opus, "OPUS", "Opus") },
    Row { mse: &["flac"], ..row(Codec::Pcma, "PCMA", "G711") },
    Row { mse: &["flac"], ..row(Codec::Pcmu, "PCMU", "G711") },
    Row { mse: &["mp4a"], mse_rest: aac_object, ..row(Codec::Aac, "MPEG4-GENERIC", "MPEG-4 Audio") },
    Row { mse: &["flac"], ..row(Codec::L16, "L16", "LPCM") },
    row(Codec::Vp8, "VP8", "VP8"),
    row(Codec::Vp9, "VP9", "VP9"),
    row(Codec::Av1, "AV1", "AV1"),
    row(Codec::Mpeg4Video, "MP4V-ES", "MPEG-4 Video"),
    row(Codec::Mpeg12Video, "MPV", "MPEG-1/2 Video"),
    row(Codec::G722, "G722", "G722"),
    row(Codec::G726, "G726-32", "G726"),
    row(Codec::MpegAudio, "MPA", "MPEG-1/2 Audio"),
    row(Codec::Ac3, "AC3", "AC3"),
    // MediaMTX has no E-AC-3: it relays one as a generic format, so its label here is oxrtc's own.
    row(Codec::Eac3, "EAC3", "E-AC3"),
    row(Codec::Flac, "FLAC", "FLAC"),
    row(Codec::L8, "L8", "LPCM"),
    row(Codec::L24, "L24", "LPCM"),
    row(Codec::Klv, "KLV", "KLV"),
    // MediaMTX labels an encoding it has no format for "Generic".
    row(Codec::PassVideo, "PASS-THROUGH", "Generic"),
    row(Codec::PassAudio, "PASS-THROUGH", "Generic"),
    row(Codec::PassData, "PASS-THROUGH", "Generic"),
];

fn row_of(codec: Codec) -> Option<&'static Row> {
    ROWS.iter().find(|row| row.codec == codec)
}

/// go2rtc's (SDP's) upper-case codec name.
pub(crate) fn sdp_name(codec: Codec) -> &'static str {
    row_of(codec).map_or("UNKNOWN", |row| row.sdp)
}

/// MediaMTX's label of a codec.
pub(crate) fn label(codec: Codec) -> &'static str {
    row_of(codec).map_or("Generic", |row| row.label)
}

/// The codecs an MSE `codecs=` entry (`family`, lower case, and what follows
/// its first dot) asks for, in table order.
pub(crate) fn from_mse(family: &str, rest: &str) -> Vec<Codec> {
    ROWS.iter().filter(|row| row.mse.contains(&family) && (row.mse_rest)(rest)).map(|row| row.codec).collect()
}

/// The RFC 6381 families an MSE `codecs=` entry asks `codec` with: none for a
/// codec a browser has no name for.
pub(crate) fn from_mse_names(codec: Codec) -> &'static [&'static str] {
    row_of(codec).map_or(&[], |row| row.mse)
}

/// Whether the API names `codec`, or why not.
pub fn carries(codec: Codec) -> Carry {
    match row_of(codec) {
        Some(_) => Carry::Yes,
        None => Carry::No(oxrtc_core::carry::UNLISTED),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_codec_has_one_row_in_the_order_of_all() {
        oxrtc_core::carry::assert_every_codec_listed("oxrtc-api", carries);
        assert_eq!(ROWS.iter().map(|row| row.codec).collect::<Vec<_>>(), Codec::ALL);
    }

    #[test]
    fn the_names_are_the_ones_the_matches_had() {
        assert_eq!(sdp_name(Codec::Aac), "MPEG4-GENERIC");
        assert_eq!(sdp_name(Codec::PassAudio), "PASS-THROUGH");
        assert_eq!(label(Codec::Pcma), "G711");
        assert_eq!(label(Codec::L24), "LPCM");
        assert_eq!(label(Codec::PassData), "Generic");
        assert_eq!(label(Codec::Eac3), "E-AC3");
    }

    #[test]
    fn an_mse_entry_names_its_codecs() {
        assert_eq!(from_mse("avc3", "64001f"), [Codec::H264]);
        assert_eq!(from_mse("hev1", "1.6.L120.90"), [Codec::H265]);
        assert_eq!(from_mse("mp4a", "40.2"), [Codec::Aac]);
        assert_eq!(from_mse("mp4a", "40"), [Codec::Aac]);
        assert!(from_mse("mp4a", "69").is_empty(), "MP3 is not AAC");
        assert_eq!(from_mse("opus", ""), [Codec::Opus]);
        assert_eq!(from_mse("flac", ""), [Codec::Pcma, Codec::Pcmu, Codec::L16]);
        assert!(from_mse("vp09", "00").is_empty());
    }
}
