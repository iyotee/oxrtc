//! What each web output of the API takes, per codec (F30 CDC3): the lists the
//! routes ask a stream for, kept once, and [`serves`], the answer
//! `docs/CODECS.md` holds its columns to.
//!
//! A route's list used to be written in the route (`mp4.rs`, `ts.rs`,
//! `hls/routes.rs`) and ended up different in each; a lane that lets an output
//! take a new codec adds it to the list here and the document's test says which
//! cell to flip.

use oxrtc_core::{Carry, Codec};

/// A web output of the API that serves media to a browser or a player.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Output {
    /// `stream.mp4`, fragmented, as go2rtc's.
    StreamMp4,
    /// `/api/ws` in `mse` mode, and its `mp4` and `hls` siblings that ride the
    /// same fMP4 writer.
    Mse,
    /// HLS with fMP4 segments.
    HlsFmp4,
    /// HLS with MPEG-TS segments.
    HlsTs,
    /// `stream.ts`, a live MPEG-TS.
    StreamTs,
}

/// Every codec `stream.mp4`, MSE and HLS fMP4 may ask the fMP4 writer for, in
/// the order every egress shares (what `?video=` and `?audio=` filter).
pub(crate) const MP4_WRITABLE: &[Codec] =
    &[Codec::H264, Codec::H265, Codec::Aac, Codec::Opus, Codec::Pcma, Codec::Pcmu, Codec::L16];

/// Every codec `stream.ts` may ask the MPEG-TS writer for.
pub(crate) const TS_WRITABLE: &[Codec] = &[Codec::H264, Codec::H265, Codec::Aac, Codec::Opus];

/// What an HLS playlist with MPEG-TS segments carries: go2rtc's default of
/// `stream.ts`, with no `?video=` or `?audio=` to widen it.
pub(crate) const HLS_TS: &[Codec] = &[Codec::H264, Codec::H265, Codec::Aac];

/// Whether `output` takes `codec`, or why not: what its list says, then what
/// the writer behind it carries, then whether the API can name it.
pub fn serves(output: Output, codec: Codec) -> Carry {
    let (list, writer): (&[Codec], fn(Codec) -> Carry) = match output {
        Output::StreamMp4 | Output::HlsFmp4 | Output::Mse => (MP4_WRITABLE, oxrtc_mp4::carries),
        Output::HlsTs => (HLS_TS, oxrtc_mpegts::carries),
        Output::StreamTs => (TS_WRITABLE, oxrtc_mpegts::carries),
    };
    if output == Output::Mse && crate::codecs::from_mse_names(codec).is_empty() {
        return Carry::No("no `codecs=` family names it: a browser cannot ask for it");
    }
    match (list.contains(&codec), writer(codec)) {
        (true, Carry::Yes) => Carry::Yes,
        (_, Carry::No(why)) => Carry::No(why),
        (false, Carry::Yes) => Carry::No("the writer takes it; this output does not ask for it yet"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Output; 5] = [Output::StreamMp4, Output::Mse, Output::HlsFmp4, Output::HlsTs, Output::StreamTs];

    #[test]
    fn every_codec_is_served_or_listed_with_a_reason() {
        for output in ALL {
            oxrtc_core::carry::assert_every_codec_listed("oxrtc-api (outputs)", |codec| serves(output, codec));
        }
    }

    #[test]
    fn what_an_output_asks_for_its_writer_carries() {
        for (list, writer) in [
            (MP4_WRITABLE, oxrtc_mp4::carries as fn(Codec) -> Carry),
            (TS_WRITABLE, oxrtc_mpegts::carries),
            (HLS_TS, oxrtc_mpegts::carries),
        ] {
            for codec in list {
                assert!(writer(*codec).is_yes(), "{codec:?} is asked for and not written");
            }
        }
    }

    #[test]
    fn the_defaults_of_go2rtc_are_served() {
        for codec in [Codec::H264, Codec::H265, Codec::Aac] {
            for output in ALL {
                assert!(serves(output, codec).is_yes(), "{output:?} {codec:?}");
            }
        }
    }

    #[test]
    fn a_picture_codec_the_writers_lack_is_refused_by_name() {
        assert!(!serves(Output::StreamMp4, Codec::Vp9).is_yes());
        assert!(!serves(Output::StreamTs, Codec::Pcma).is_yes());
    }
}
