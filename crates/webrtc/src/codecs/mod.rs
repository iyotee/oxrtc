//! The one table between oxrtc's codecs and str0m's (F30 CDC2): what the
//! payload chooser, the offer reader and the configuration of an answer used to
//! each decide with a match of their own.
//!
//! A [`Row`] says, for one codec: the str0m codec it is on the wire, whether a
//! track can be sent on it (G.711 only at 8 kHz), whether an offered payload
//! of str0m's codec is this one at this clock rate, and how the configuration
//! of an answer enables it. A row is a line of a family file (`video.rs`,
//! `audio.rs`) and the family is a line of [`ROWS`]: a lane that carries a
//! codec on WebRTC adds a file and a line, and edits no match.

mod audio;
mod video;

use oxrtc_core::{Carry, Codec, TrackInfo};
use str0m::RtcConfig;
use str0m::format::Codec as RtcCodec;

use crate::offer::OfferedCodecs;

/// What enabling a codec in an answer's configuration may depend on.
pub(crate) struct Enabling<'a> {
    /// The tracks the subscription delivers.
    pub(crate) tracks: &'a [TrackInfo],
    /// What the browser's offer lists.
    pub(crate) offered: &'a OfferedCodecs,
}

/// One codec on WebRTC.
pub(crate) struct Row {
    /// The oxrtc codec.
    pub(crate) codec: Codec,
    /// The same codec as str0m names it.
    pub(crate) rtc: RtcCodec,
    /// Whether a track of this codec is sent on it (the clock rule: G.711 is
    /// only sent at 8 kHz).
    pub(crate) sendable: fn(&TrackInfo) -> bool,
    /// Whether an offered payload of `rtc` at this clock rate is this codec.
    pub(crate) offered: fn(u32) -> bool,
    /// Enables the codec in a configuration that offers and accepts it as it is.
    pub(crate) enable: fn(RtcConfig) -> RtcConfig,
    /// Enables the codec in an answer's configuration, when that depends on
    /// the tracks and the offer (H.265 takes the camera's profile); `enable`
    /// otherwise.
    pub(crate) answer: Option<fn(RtcConfig, &Enabling<'_>) -> RtcConfig>,
    /// Whether a browser's microphone may be received on it (`mic.rs`).
    pub(crate) mic: bool,
}

/// Every codec WebRTC carries: add a family file, add its rows.
fn rows() -> impl Iterator<Item = &'static Row> {
    [video::ROWS, audio::ROWS].into_iter().flatten()
}

/// The codecs of [`rows`] the WebRTC egress does not send yet, each with the reason.
const UNSUPPORTED: &[(Codec, &str)] = &[
    (Codec::Jpeg, "browsers have no Motion JPEG payload on WebRTC"),
    (Codec::Vp8, "str0m negotiates VP8 but nothing is sent on it yet (F30 WEB5)"),
    (Codec::Vp9, "str0m negotiates VP9 but nothing is sent on it yet (F30 WEB5)"),
    (Codec::Av1, "str0m negotiates AV1 but nothing is sent on it yet (F30 WEB5)"),
    (Codec::Mpeg4Video, "no browser decodes MPEG-4 Part 2; the derived H.264 carries it (F30 CDC5)"),
    (Codec::Mpeg12Video, "no browser decodes MPEG-1/2 video; the derived H.264 carries it (F30 CDC5)"),
    (Codec::Aac, "WebRTC has no AAC payload; the derived Opus carries it (F30 CDC6)"),
    (Codec::L16, "browsers have no L16 payload on WebRTC; the derived Opus carries it (F30 CDC6)"),
    (Codec::G722, "str0m has no G.722 payload (F30 AUD2: the derived Opus carries it)"),
    (Codec::G726, "browsers have no G.726 payload; the derived Opus carries it (F30 CDC6)"),
    (Codec::MpegAudio, "browsers have no MPEG audio payload on WebRTC; the derived Opus carries it (F30 CDC6)"),
    (Codec::Ac3, "browsers have no AC-3 payload on WebRTC; the derived Opus carries it (F30 CDC6)"),
    (Codec::Eac3, "browsers have no E-AC-3 payload on WebRTC; the derived Opus carries it (F30 CDC6)"),
    (Codec::Flac, "browsers have no FLAC payload on WebRTC; the derived Opus carries it (F30 CDC6)"),
    (Codec::L8, "browsers have no L8 payload on WebRTC; the derived Opus carries it (F30 CDC6)"),
    (Codec::L24, "browsers have no L24 payload on WebRTC; the derived Opus carries it (F30 CDC6)"),
    (Codec::Klv, "KLV rides a data channel, not an RTP payload (F30 MPG7)"),
    (Codec::PassVideo, "pass-through is for RTSP only (F30 CDC7)"),
    (Codec::PassAudio, "pass-through is for RTSP only (F30 CDC7)"),
    (Codec::PassData, "pass-through is for RTSP only (F30 CDC7)"),
];

/// The row of `codec`.
pub(crate) fn row(codec: Codec) -> Option<&'static Row> {
    rows().find(|row| row.codec == codec)
}

/// The str0m codec `codec` is sent as.
pub(crate) fn rtc_codec(codec: Codec) -> Option<RtcCodec> {
    row(codec).map(|row| row.rtc)
}

/// The oxrtc codec an offered str0m payload of `rtc` at `clock_rate` is.
pub(crate) fn from_rtc(rtc: RtcCodec, clock_rate: u32) -> Option<Codec> {
    rows().find(|row| row.rtc == rtc && (row.offered)(clock_rate)).map(|row| row.codec)
}

/// Whether `track` can be sent on WebRTC (the row's clock rule).
pub(crate) fn sendable(track: &TrackInfo) -> bool {
    row(track.codec).is_some_and(|row| (row.sendable)(track))
}

/// Enables `codec` in an answer's configuration (unchanged when no row).
pub(crate) fn enable(config: RtcConfig, codec: Codec, enabling: &Enabling<'_>) -> RtcConfig {
    match row(codec) {
        Some(row) => match row.answer {
            Some(answer) => answer(config, enabling),
            None => (row.enable)(config),
        },
        None => config,
    }
}

/// Enables `codec` as it is (unchanged when no row): the configuration of a
/// peer that offers or accepts whatever the core carries.
pub(crate) fn enable_plain(config: RtcConfig, codec: Codec) -> RtcConfig {
    match row(codec) {
        Some(row) => (row.enable)(config),
        None => config,
    }
}

/// The codec and kind of what a peer sent on `rtc`, whatever its clock rate.
pub(crate) fn peer_codec(rtc: RtcCodec) -> Option<(Codec, oxrtc_core::MediaKind)> {
    rows().find(|row| row.rtc == rtc).map(|row| (row.codec, row.codec.kind()))
}

/// The codec a browser's microphone line of `rtc` at `clock_rate` is, when a
/// microphone may be received on it.
pub(crate) fn mic_codec(rtc: RtcCodec, clock_rate: u32) -> Option<Codec> {
    rows().find(|row| row.mic && row.rtc == rtc && (row.offered)(clock_rate)).map(|row| row.codec)
}

/// Whether the WebRTC egress sends `codec`, or why not.
pub fn carries(codec: Codec) -> Carry {
    let carried: Vec<Codec> = rows().map(|row| row.codec).collect();
    Carry::from_tables(codec, &carried, UNSUPPORTED)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_codec_is_carried_or_listed_with_a_reason() {
        oxrtc_core::carry::assert_every_codec_listed("oxrtc-webrtc", carries);
        for (codec, _) in UNSUPPORTED {
            assert!(row(*codec).is_none(), "{codec:?} is both a row and listed as unsupported");
        }
    }

    #[test]
    fn a_codec_has_one_row_and_a_str0m_codec_maps_back() {
        for codec in Codec::ALL {
            assert!(rows().filter(|row| row.codec == codec).count() <= 1, "{codec:?} has two rows");
        }
        for row in rows() {
            let clock = if row.codec.kind() == oxrtc_core::MediaKind::Video { 90_000 } else { 8000 };
            let back = from_rtc(row.rtc, clock);
            assert!(back == Some(row.codec) || back.is_none(), "{:?} maps back to {back:?}", row.codec);
        }
    }

    #[test]
    fn g711_is_only_sent_at_8_khz_and_opus_always() {
        assert!(sendable(&TrackInfo::audio(Codec::Pcma, 8000, 1)));
        assert!(!sendable(&TrackInfo::audio(Codec::Pcma, 16_000, 1)));
        assert!(!sendable(&TrackInfo::audio(Codec::Pcmu, 16_000, 1)));
        assert!(sendable(&TrackInfo::audio(Codec::Opus, 48_000, 2)));
        assert!(!sendable(&TrackInfo::video(Codec::Vp8)));
        assert_eq!(from_rtc(RtcCodec::PCMA, 16_000), None);
        assert_eq!(from_rtc(RtcCodec::PCMA, 8000), Some(Codec::Pcma));
    }
}
